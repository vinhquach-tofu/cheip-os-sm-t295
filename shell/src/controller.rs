//! Collega la UI Slint ai dati. Il cuore (shell, sistema, calendario, note,
//! OTA) sta qui; telefono, messaggi, browser, file e impostazioni nei moduli ctl_*.

use crate::calendar as cal;
use crate::store::Store;
use crate::system as sys;
use crate::update;
use crate::*;
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

pub const VERSION: &str = env!("CHEIP_VERSION");

/// Esegue un blocco con ui e stato, ignorando la chiamata se la finestra non esiste più
#[macro_export]
macro_rules! with {
    ($ui:expr, $st:expr, |$u:ident, $s:ident $(, $a:ident)*| $body:block) => {{
        let w = $ui.as_weak();
        let st = $st.clone();
        move |$($a),*| {
            let Some($u) = w.upgrade() else { return };
            #[allow(unused_mut)]
            let mut $s = st.borrow_mut();
            $body
        }
    }};
}

pub struct Toggle {
    pub id: &'static str,
    pub label: &'static str,
    pub on: bool,
}

pub struct Recent {
    pub id: String,
    pub name: String,
    pub android: bool,
}

static TAB_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct Tab {
    pub id: u64,
    pub history: Vec<String>,
    pub page: Option<crate::web::Page>,
    pub error: String,
    pub loading: bool,
}

impl Default for Tab {
    fn default() -> Self {
        Tab { id: TAB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed), history: vec![], page: None, error: String::new(), loading: false }
    }
}

#[derive(Default)]
pub struct CallState {
    pub path: String,
    pub number: String,
    pub incoming: bool,
    pub answered_at: Option<i64>,
    pub started_at: i64,
}

pub struct State {
    pub store: Store,
    pub live: bool,
    pub today: NaiveDate,
    pub cal_year: i32,
    pub cal_month: u32,
    pub cal_sel: u32,
    pub toggles: Vec<Toggle>,
    pub recents: Vec<Recent>,
    pub search: String,
    pub note_filter: i32,
    pub modem_ok: bool,
    pub call: Option<CallState>,
    /// call audio path open (voice::start ran for this call)
    pub voice_on: bool,
    pub missed: i32,
    pub open_thread: String,
    /// Messages multi-select: ticked conversations (numbers) and ticked
    /// messages of the open one
    pub msg_sel: Vec<String>,
    pub msg_pick: Vec<crate::store::Message>,
    pub notifs: Vec<NotifItem>,
    /// Notification history: last 50 posted, newest first (Settings > Notification history)
    pub hist: std::collections::VecDeque<NotifItem>,
    pub next_notif: i32,
    /// work in progress -> its notification id (see work_notif)
    pub work: std::collections::HashMap<String, i32>,
    pub ring_timer: Option<slint::Timer>,
    pub hud_timer: Option<slint::Timer>,
    pub headsup_timer: Option<slint::Timer>,
    pub screen_off: bool,
    pub tabs: Vec<Tab>,
    pub tab: usize,
    pub cwd: PathBuf,
    pub entries: Vec<crate::files::Entry>,
    pub scroll_gen: i32,
    pub fx: crate::ctl_files::FilesState,
    /// the focused text field's rectangle (window coordinates): a tap above
    /// the keyboard and outside it dismisses the keyboard
    pub kb_rect: Option<(f32, f32, f32, f32)>,
}

pub type Shared = Rc<RefCell<State>>;

thread_local! {
    static STATE: RefCell<Option<Shared>> = const { RefCell::new(None) };
    /// App Lock: the app waiting for the PIN / pattern (id, x, y, size)
    static APPLOCK_PENDING: RefCell<Option<(String, f32, f32, f32)>> = const { RefCell::new(None) };
    /// App Lock: the next open of this id skips the prompt (one shot)
    static APPLOCK_BYPASS: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Stato condiviso dal thread della UI, per le risposte dei thread di lavoro
pub fn shared() -> Option<Shared> {
    STATE.with(|s| s.borrow().clone())
}

pub fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

pub fn initial(s: &str) -> SharedString {
    s.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "#".into()).into()
}

/// "22:47" today, "Yesterday", otherwise "Nov 25"
pub fn when(ts: i64, now: NaiveDateTime) -> String {
    let Some(t) = chrono::DateTime::from_timestamp(ts, 0).map(|d| d.with_timezone(&Local).naive_local()) else { return String::new() };
    let days = (now.date() - t.date()).num_days();
    match days {
        0 => format!("{:02}:{:02}", t.hour(), t.minute()),
        1 => "Yesterday".into(),
        _ => cal::short_label(t.date()),
    }
}

/// App di sistema: (id, nome, nel dock)
pub const SYSTEM_APPS: [(&str, &str, bool); 23] = [
    ("phone", "Phone", true),
    ("messages", "Messages", true),
    ("browser", "Browser", true),
    ("camera", "Camera", true),
    ("files", "Files", false),
    ("calendar", "Calendar", false),
    ("notes", "Notes", false),
    ("clock", "Clock", false),
    ("calculator", "Calculator", false),
    ("settings", "Settings", false),
    ("store", "Store", false),
    ("detox", "Detox", false),
    ("2048", "2048", false),
    ("tower", "Tower", false),
    ("weather", "Weather", false),
    ("music", "Music", false),
    ("radio", "Radio & Podcasts", false),
    ("mail", "Mail", false),
    ("novagram", "Novagram", false),
    ("maps", "Maps", false),
    ("code", "Code", false),
    ("remote", "Remote", false),
    ("gadgets", "Gadgets", false),
];

/// Apps for hardware not every device has: they exist only where the device
/// ships their helper
pub fn supported(id: &str) -> bool {
    match id {
        #[cfg(not(target_arch = "wasm32"))]
        // the screenshots show it on any machine (no infrared there)
        "remote" => crate::ctl_remote::available() || std::env::var("CHEIP_ONLY").is_ok_and(|v| v == "remote"),
        #[cfg(target_arch = "wasm32")]
        "remote" => false,
        _ => true,
    }
}

/// Cheip apps that start out of the home: installed from the Store
/// ("code" stays built-in so Linux Terminal & Code always open reliably)
pub const OPTIONAL_APPS: [&str; 7] = ["music", "radio", "weather", "2048", "tower", "novagram", "maps"];

/// System apps that stay (no "Uninstall"): calls, texts, the clock and
/// alarms, plus Settings and the Store (without them nothing could be put back)
pub const FIXED_APPS: [&str; 6] = ["phone", "messages", "clock", "settings", "store", "detox"];

/// An uninstalled app leaves nothing behind: its data and settings go with it
pub fn wipe_app_data(d: &mut crate::store::Data, id: &str) {
    match id {
        "notes" => d.notes.clear(),
        "calendar" => d.events.clear(),
        "browser" => d.bookmarks.clear(),
        "weather" => d.cities.clear(),
        #[cfg(feature = "native")]
        "mail" => crate::mail::forget_account(),
        #[cfg(feature = "native")]
        "novagram" => crate::ctl_novagram::forget(),
        #[cfg(feature = "native")]
        "maps" => crate::ctl_maps::forget(),
        #[cfg(feature = "native")]
        "code" => crate::ctl_code::forget(),
        _ => {}
    }
    let pre = format!("{id}_");
    d.prefs.retain(|k, _| !k.starts_with(&pre));
    if id == "browser" {
        if let Ok(home) = std::env::var("HOME") {
            let _ = std::fs::remove_dir_all(std::path::Path::new(&home).join(".local/share/cheip-web"));
            let _ = std::fs::remove_dir_all(std::path::Path::new(&home).join(".cache/cheip-web"));
        }
    }
}

/// System apps removed from the Store (prefs "removed_apps"), hidden everywhere
pub static REMOVED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Optional Cheip apps the user added from the Store (prefs "optional_on")
pub static OPTIONAL_ON: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn removed(id: &str) -> bool {
    if !supported(id) {
        return true;
    }
    if OPTIONAL_APPS.contains(&id) {
        return !OPTIONAL_ON.lock().map(|r| r.iter().any(|x| x == id)).unwrap_or(false);
    }
    REMOVED.lock().map(|r| r.iter().any(|x| x == id)).unwrap_or(false)
}

pub fn glyph(ui: &AppWindow, id: &str) -> SharedString {
    let i = ui.global::<Icons>();
    // a website on the home: the glyph picked when it was added
    if id.starts_with("web:") {
        return match crate::ctl_browser::shortcut_glyph(id).as_str() {
            "star" => i.get_star_f(),
            "music" => i.get_music_f(),
            "video" => i.get_video_f(),
            "message" => i.get_message_f(),
            "doc" => i.get_doc_f(),
            "bag" => i.get_bag_f(),
            _ => i.get_globe_f(),
        };
    }
    match id {
        "phone" => i.get_app_phone(),
        "messages" => i.get_app_messages(),
        "browser" => i.get_app_browser(),
        "camera" => i.get_app_camera(),
        "files" => i.get_app_files(),
        "calendar" => i.get_app_calendar(),
        "notes" => i.get_app_notes(),
        "clock" => i.get_app_clock(),
        "settings" | "system" => i.get_app_settings(),
        "log" => i.get_code_f(),
        "calculator" => i.get_app_calculator(),
        "store" => i.get_app_store(),
        "detox" => i.get_app_detox(),
        "2048" => i.get_app_g2048(),
        "tower" => i.get_app_tower(),
        "weather" => i.get_app_weather(),
        "music" => i.get_app_music(),
        "radio" => i.get_app_radio(),
        "mail" => i.get_app_mail(),
        "remote" => i.get_app_remote(),
        "novagram" => i.get_app_novagram(),
        "maps" => i.get_app_maps(),
        "code" => i.get_app_code(),
        "gadgets" => i.get_dashboard_f(),
        "linux.firefox" | "linux.chromium" | "linux.epiphany" => i.get_app_browser(),
        "linux.amberol" => i.get_music_f(),
        "linux.foliate" => i.get_doc_f(),
        "linux.tuba" => i.get_message_f(),
        "linux.dialect" => i.get_language_f(),
        "linux.gnome-text-editor" => i.get_edit_f(),
        "linux.gnome-console" => i.get_code_f(),
        "linux.gnome-chess" => i.get_star_f(),
        "linux.loupe" => i.get_picture_f(),
        "linux.gnome-weather" => i.get_sun_f(),
        "linux.gnome-sudoku" => i.get_keypad_f(),
        "linux.gnome-mines" => i.get_flag_f(),
        "linux.warp" => i.get_send_f(),
        "linux.flare" | "linux.dino" => i.get_message_f(),
        "linux.komikku" => i.get_doc_f(),
        "linux.solanum" => i.get_timer_f(),
        "wifi" => i.get_wifi_f(),
        "dati" => i.get_data_f(),
        "bt" => i.get_bluetooth_f(),
        "torcia" => i.get_torch_f(),
        "rot" => i.get_rotate_f(),
        "abright" => i.get_auto_bright_f(),
        "eco" => i.get_leaf_f(),
        "night" => i.get_nightlight_f(),
        "dark" => i.get_moon_f(),
        "dnd" => i.get_dnd_f(),
        "airplane" => i.get_airplane_f(),
        "hotspot" => i.get_hotspot_f(),
        "android" => i.get_android_f(),
        "alarm" => i.get_alarm_f(),
        "gps" => i.get_location_f(),
        "shot" => i.get_camera_f(),
        "rec" => i.get_video_f(),
        "caffeine" => i.get_lightbulb(),
        "gray" => i.get_contrast_f(),
        "tlock" => i.get_lock_f(),
        "perf" => i.get_dashboard_f(),
        "sleeptimer" => i.get_hourglass_f(),
        "clean" => i.get_leaf_f(),
        "mini" => i.get_app_calculator(),
        "adblock" => i.get_shield_f(),
        // other Linux apps installed on the tablet (from Code): glyph by kind
        _ if id.starts_with("linux.") => {
            let cat = crate::linux_apps::app(id).map(|a| a.category).unwrap_or_default();
            match cat.as_str() {
                "Music" => i.get_music_f(),
                "Video" => i.get_video_f(),
                "Books" | "Office" => i.get_doc_f(),
                "Social" => i.get_message_f(),
                "Games" => i.get_star_f(),
                "Photos" => i.get_picture_f(),
                "Weather" => i.get_sun_f(),
                "Internet" | "Maps" => i.get_globe_f(),
                "System" => i.get_app_settings(),
                _ => i.get_code_f(),
            }
        }
        _ => i.get_android_f(),
    }
}

impl State {
    fn new(store: Store, now: NaiveDateTime, live: bool) -> Self {
        let today = now.date();
        let wifi = !live || sys::wifi_on();
        State {
            store,
            live,
            today,
            cal_year: today.year(),
            cal_month: today.month(),
            cal_sel: today.day(),
            toggles: vec![
                Toggle { id: "wifi", label: "Internet", on: wifi },
                Toggle { id: "bt", label: "Bluetooth", on: false },
                Toggle { id: "dnd", label: "Do Not Disturb", on: false },
                Toggle { id: "dark", label: "Dark theme", on: true },
                Toggle { id: "torcia", label: "Flashlight", on: false },
                Toggle { id: "dati", label: "Mobile data", on: false },
                Toggle { id: "eco", label: "Battery Saver", on: false },
                Toggle { id: "night", label: "Night Light", on: false },
                Toggle { id: "rot", label: "Auto-rotate", on: false },
                Toggle { id: "abright", label: "Adaptive brightness", on: false },
                Toggle { id: "detox", label: "Detox", on: false },
                Toggle { id: "airplane", label: "Airplane mode", on: false },
                Toggle { id: "alarm", label: "Alarm", on: false },
                Toggle { id: "android", label: "Android", on: false },
                Toggle { id: "gps", label: "Location", on: false },
                Toggle { id: "shot", label: "Screenshot", on: false },
                Toggle { id: "rec", label: "Record", on: false },
                Toggle { id: "caffeine", label: "Caffeine", on: false },
                Toggle { id: "gray", label: "Reading", on: false },
                Toggle { id: "tlock", label: "Touch lock", on: false },
                Toggle { id: "perf", label: "Balanced", on: false },
                Toggle { id: "sleeptimer", label: "Sleep timer", on: false },
                Toggle { id: "clean", label: "Clean RAM", on: false },
                Toggle { id: "mini", label: "Mini tools", on: false },
                Toggle { id: "adblock", label: "Ad blocker", on: false },
            ],
            recents: Vec::new(),
            search: String::new(),
            note_filter: 0,
            modem_ok: false,
            call: None,
            voice_on: false,
            missed: 0,
            open_thread: String::new(),
            msg_sel: Vec::new(),
            msg_pick: Vec::new(),
            notifs: Vec::new(),
            hist: std::collections::VecDeque::new(),
            next_notif: 1,
            work: Default::default(),
            ring_timer: None,
            hud_timer: None,
            headsup_timer: None,
            screen_off: false,
            tabs: vec![Tab::default()],
            tab: 0,
            cwd: crate::files::home(),
            entries: Vec::new(),
            scroll_gen: 0,
            fx: Default::default(),
            kb_rect: None,
        }
    }

    pub fn toggle_on(&self, id: &str) -> bool {
        if matches!(id, "wifi" | "bt" | "dati") && self.toggles.iter().any(|t| t.id == "airplane" && t.on) {
            return false;
        }
        self.toggles.iter().find(|t| t.id == id).map(|t| t.on).unwrap_or(false)
    }

    /// Aggiunge una notifica all'elenco, senza suoni né banner
    pub fn notify(&mut self, app_id: &str, title: &str, text: &str) -> NotifItem {
        let now = Local::now();
        let item = NotifItem {
            id: self.next_notif,
            app: title.into(),
            app_id: app_id.into(),
            glyph: icon_path(app_id).into(),
            time: format!("{:02}:{:02}", now.hour(), now.minute()).into(),
            text: text.into(),
            android: !SYSTEM_APPS.iter().any(|(id, _, _)| *id == app_id) && app_id != "system",
            progress: -1.0,
            actions: 0,
        };
        self.next_notif += 1;
        self.notifs.retain(|n| !(n.app_id == item.app_id && n.app == item.app));
        self.notifs.insert(0, item.clone());
        self.notifs.truncate(8);
        self.hist.push_front(item.clone());
        self.hist.truncate(50);
        item
    }
}

thread_local! {
    static UI: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
}

/// A notification for work in progress (install, download, Android start):
/// one card per `key`, updated in place; `p` from 0 to 1, or None when done
/// (the card stays with its final text). Callable from any thread
pub fn work_notif(key: &str, app_id: &str, title: &str, text: &str, p: Option<f32>) {
    let (key, app_id, title, text) = (key.to_string(), app_id.to_string(), title.to_string(), text.to_string());
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = ui_handle() else { return };
        let Some(st) = shared() else { return };
        let mut s = st.borrow_mut();
        // turned off for this app in Settings > Notifications: no card either
        if notif_off(&s, &app_id) {
            return;
        }
        let now = Local::now();
        let id = s.work.get(&key).copied().unwrap_or_else(|| {
            let id = s.next_notif;
            s.next_notif += 1;
            id
        });
        s.work.insert(key, id);
        s.notifs.retain(|n| n.id != id);
        s.notifs.insert(0, NotifItem {
            id,
            app: title.into(),
            app_id: app_id.clone().into(),
            glyph: icon_path(&app_id).into(),
            time: format!("{:02}:{:02}", now.hour(), now.minute()).into(),
            text: text.into(),
            android: false,
            progress: p.unwrap_or(-1.0),
            actions: 0,
        });
        s.notifs.truncate(8);
        push_notifs(&ui, &s);
    });
}

/// A short message at the bottom of the screen, from any thread
pub fn toast_any(text: &str) {
    let text = text.to_string();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui_handle() {
            toast(&ui, &text);
        }
    });
}

pub fn ui_handle() -> Option<AppWindow> {
    UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade()))
}

/// The focused field moved: remember its rectangle (window coordinates)
pub fn kb_set_rect(x: f32, y: f32, w: f32, h: f32) {
    if let Some(st) = shared() {
        if let Ok(mut s) = st.try_borrow_mut() {
            s.kb_rect = Some((x, y, w, h));
        }
    }
}

/// The keyboard closed: forget the field rectangle
pub fn kb_clear_rect() {
    if let Some(st) = shared() {
        if let Ok(mut s) = st.try_borrow_mut() {
            s.kb_rect = None;
        }
    }
}

/// A tap on the non-editing part of the Code app asked to dismiss the keyboard
pub fn kb_dismiss() {
    if let Some(ui) = ui_handle() {
        let shell = ui.global::<Shell>();
        if shell.get_kb_open() {
            shell.set_kb_blur(shell.get_kb_blur() + 1);
        }
    }
}

/// A tap landed at (x, y) in window coordinates: if the on-screen keyboard is
/// open for one of our text fields and the tap is above the keyboard, outside
/// the field being typed in, ask the interface to dismiss the keyboard. Runs on
/// the UI thread (queued by the device touch hook).
pub fn kb_tap_outside(x: f32, y: f32) {
    let Some(ui) = ui_handle() else { return };
    let shell = ui.global::<Shell>();
    if !shell.get_kb_open() || shell.get_screen_off() || shell.get_wl_kb() || !shell.get_kb_field() {
        return;
    }
    let top = shell.get_kb_top();
    if y >= top - 4.0 {
        return;
    }
    let rect = shared().and_then(|st| st.try_borrow().ok().and_then(|s| s.kb_rect));
    if let Some((rx, ry, rw, rh)) = rect {
        // a little slack around the field: a tap on its edge is still on it
        if x >= rx - 6.0 && x <= rx + rw + 6.0 && y >= ry - 6.0 && y <= ry + rh + 6.0 {
            return;
        }
    }
    shell.set_kb_blur(shell.get_kb_blur() + 1);
}

/// Percorso dell'icona di un'app (stesse icone del launcher)
pub fn icon_path(app_id: &str) -> String {
    ui_handle().map(|ui| glyph(&ui, app_id).to_string()).unwrap_or_default()
}

/// Notifica completa: elenco, banner in alto, suono e vibrazione secondo la modalità
/// Notifications turned off for this app in its options
pub fn notif_off(st: &State, app_id: &str) -> bool {
    st.store.data.prefs.get("notif_off").map(|v| v.split(',').any(|x| x == app_id)).unwrap_or(false)
}

/// The notification's id, or -1 when this app's notifications are off
pub fn post(ui: &AppWindow, st: &mut State, app_id: &str, title: &str, text: &str, sound: crate::feedback::Sound) -> i32 {
    if notif_off(st, app_id) {
        return -1;
    }
    let item = st.notify(app_id, title, text);
    let id = item.id;
    push_notifs(ui, st);
    push_apps(ui, st);
    let shell = ui.global::<Shell>();
    let in_app = shell.get_app_open() && shell.get_app_id() == app_id;
    // Detox: only calls, messages and the system speak up; the rest waits
    // quietly in the shade
    if crate::ctl_detox::quiet(ui, app_id) {
        return id;
    }
    // Do Not Disturb: into the shade without a sound, a buzz or a banner
    if st.toggle_on("dnd") {
        return id;
    }
    if !in_app {
        shell.set_headsup(item);
        shell.set_headsup_shown(true);
        let t = slint::Timer::default();
        t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(4200), || {
            if let Some(ui) = ui_handle() {
                ui.global::<Shell>().set_headsup_shown(false);
            }
        });
        st.headsup_timer = Some(t);
    }
    alert(ui, sound, 220);
    if shell.get_screen_off() && ui.global::<Sys>().get_smart_aod() {
        enter_aod(ui, 10);
    }
    id
}

thread_local! {
    static AOD_TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
    static AOD_PREV_BRIGHT: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
}

/// Show Smart Always-On Display while screen is locked/off (15s glance on battery,
/// continuous soft clock while charging, auto-blocked in Pocket Mode).
pub fn enter_aod(ui: &AppWindow, secs: u64) {
    let sh = ui.global::<Shell>();
    let sysg = ui.global::<Sys>();
    if !sh.get_screen_off() || !sysg.get_smart_aod() {
        return;
    }
    let live = shared().and_then(|st| st.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
    if live && sysg.get_has_pocket_sensor() && sysg.get_pocket_mode() && sys::proximity_near() {
        sh.set_aod_visible(false);
        AOD_TIMER.with(|t| *t.borrow_mut() = None);
        sys::set_screen(false);
        return;
    }
    if AOD_PREV_BRIGHT.with(|b| b.get().is_none()) {
        AOD_PREV_BRIGHT.with(|b| b.set(Some(sysg.get_brightness().clamp(0.08, 1.0))));
    }
    sh.set_aod_visible(true);
    let now = Local::now();
    sh.set_aod_shift(((now.minute() % 7) as i32) - 3);
    if live {
        sys::set_screen(true);
        sys_set_brightness(0.06);
    }
    let mode = sysg.get_aod_mode(); // 0 = tap 10s, 1 = always while charging, 2 = always on
    let stay_on = mode == 2 || (mode == 1 && sysg.get_charging());
    if !stay_on {
        let t = slint::Timer::default();
        t.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(secs.max(5)), || {
            let Some(ui) = ui_handle() else { return };
            let sh = ui.global::<Shell>();
            let sysg = ui.global::<Sys>();
            let m = sysg.get_aod_mode();
            let keep = m == 2 || (m == 1 && sysg.get_charging());
            if sh.get_screen_off() && !keep {
                sh.set_aod_visible(false);
                let live = shared().and_then(|st| st.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
                if live {
                    sys::set_screen(false);
                }
            }
            AOD_TIMER.with(|x| *x.borrow_mut() = None);
        });
        AOD_TIMER.with(|x| *x.borrow_mut() = Some(t));
    } else {
        AOD_TIMER.with(|x| *x.borrow_mut() = None);
    }
}

/// Leave Smart AOD cleanly and restore the user's pre-AOD brightness
pub fn exit_aod(ui: &AppWindow) {
    AOD_TIMER.with(|x| *x.borrow_mut() = None);
    ui.global::<Shell>().set_aod_visible(false);
    if let Some(prev) = AOD_PREV_BRIGHT.with(|b| b.take()) {
        ui.global::<Sys>().set_brightness(prev);
        let live = shared().and_then(|st| st.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
        if live {
            sys_set_brightness(prev);
        }
    }
}

/// Smart AOD switched off in Settings: leave the AOD glance, close any active
/// StandBy and, if the screen is off, put the panel back to sleep for real
pub fn smart_aod_off(ui: &AppWindow) {
    exit_aod(ui);
    let sh = ui.global::<Shell>();
    if sh.get_standby_active() {
        exit_standby(ui);
    }
    let live = shared().and_then(|st| st.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
    if sh.get_screen_off() && live {
        sys::set_screen(false);
    }
}

/// A custom sound file chosen in Settings, only when it still exists and is
/// a supported audio file (a missing or corrupt pick falls back to built-in)
fn custom_sound_pref(key: &str) -> Option<String> {
    let st = shared()?;
    let path = st.try_borrow().ok()?.store.data.prefs.get(key).cloned()?;
    if path.is_empty() || !crate::feedback::valid_custom(&path) {
        return None;
    }
    Some(path)
}

/// Suono o vibrazione secondo squillo / vibrazione / silenzioso
pub fn alert(ui: &AppWindow, sound: crate::feedback::Sound, vibrate_ms: u16) {
    let sys = ui.global::<Sys>();
    match sys.get_ringer() {
        0 => {
            let sound = match sound {
                crate::feedback::Sound::Notification | crate::feedback::Sound::Message => crate::feedback::Sound::Tone(sys.get_notif_tone()),
                s => s,
            };
            let custom = match sound {
                crate::feedback::Sound::Tone(_) => custom_sound_pref("notif_custom"),
                crate::feedback::Sound::Ring(_) => custom_sound_pref("ringtone_custom"),
                _ => None,
            };
            if HAS_AUDIO.with(|a| a.get()) {
                let vol = sys.get_volume();
                match custom {
                    Some(path) => {
                        // one-shot here: the looping ringtone lives in start_ring
                        let v = vol.max(0.3);
                        if !crate::feedback::custom_play(&path, v, false, sound) {
                            play_system(sound, vol);
                        }
                    }
                    None => play_system(sound, vol),
                }
            } else {
                // No sound card on this phone yet: at least feel it
                crate::feedback::vibrate(vibrate_ms.max(120));
            }
            if matches!(sound, crate::feedback::Sound::Ring(_)) && sys.get_vibrate_on_ring() {
                crate::feedback::vibrate(vibrate_ms);
            }
        }
        1 => crate::feedback::vibrate(vibrate_ms),
        _ => {}
    }
}

thread_local! {
    static TOAST: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// Messaggio breve in basso (snackbar)
pub fn toast(ui: &AppWindow, text: &str) {
    let sh = ui.global::<Shell>();
    sh.set_toast(crate::i18n::tr(text).into());
    sh.set_toast_shown(true);
    let t = slint::Timer::default();
    t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(2800), || {
        if let Some(ui) = ui_handle() {
            ui.global::<Shell>().set_toast_shown(false);
        }
    });
    TOAST.with(|x| *x.borrow_mut() = Some(t));
}

thread_local! {
    /// A user-picked ringtone is looping right now (stopped on answer/reject)
    static CUSTOM_RING_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Squillo continuo per la chiamata in arrivo
pub fn start_ring(st: &mut State) {
    if st.ring_timer.is_some() {
        return;
    }
    // Do Not Disturb: the call shows on screen, the phone stays silent
    if st.toggle_on("dnd") {
        return;
    }
    // A user-picked ringtone loops cleanly in one player until the call is
    // answered or rejected; vibration still follows the ring cycle.
    if let (Some(path), Some(ui)) = (custom_sound_pref("ringtone_custom"), ui_handle()) {
        let sys = ui.global::<Sys>();
        let vol = sys.get_volume().max(0.3);
        if sys.get_ringer() == 0 && HAS_AUDIO.with(|a| a.get())
            && crate::feedback::custom_play(&path, vol, true, crate::feedback::Sound::Ring(sys.get_ringtone()))
        {
            CUSTOM_RING_ACTIVE.with(|c| c.set(true));
            let tick = || {
                if let Some(ui) = ui_handle() {
                    let sys = ui.global::<Sys>();
                    if sys.get_ringer() != 2 && (sys.get_ringer() == 1 || sys.get_vibrate_on_ring()) {
                        crate::feedback::vibrate(900);
                    }
                }
            };
            tick();
            let t = slint::Timer::default();
            t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(crate::feedback::RING_CYCLE_MS), tick);
            st.ring_timer = Some(t);
            return;
        }
    }
    let tick = || {
        if let Some(ui) = ui_handle() {
            let tone = ui.global::<Sys>().get_ringtone();
            alert(&ui, crate::feedback::Sound::Ring(tone), 900);
        }
    };
    tick();
    let t = slint::Timer::default();
    t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(crate::feedback::RING_CYCLE_MS), tick);
    st.ring_timer = Some(t);
}

pub fn stop_ring(st: &mut State) {
    st.ring_timer = None;
    if CUSTOM_RING_ACTIVE.with(|c| c.replace(false)) {
        crate::feedback::stop_custom();
    }
}

fn show_hud(ui: &AppWindow, st: &mut State) {
    ui.global::<Shell>().set_volume_hud(true);
    let t = slint::Timer::default();
    t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(2200), || {
        if let Some(ui) = ui_handle() {
            ui.global::<Shell>().set_volume_hud(false);
        }
    });
    st.hud_timer = Some(t);
}

fn volume_step(ui: &AppWindow, st: &mut State, dir: i32) {
    let sys = ui.global::<Sys>();
    let media = media_active(ui);
    sys.set_media_active(media);
    if media {
        let v = (sys.get_media_volume() + dir as f32 / 15.0).clamp(0.0, 1.0);
        sys.set_media_volume(v);
        apply_volumes(ui);
        show_hud(ui, st);
        let _ = slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
            remember("media_volume", format!("{:.3}", v));
        });
        return;
    }
    let v = (sys.get_volume() + dir as f32 / 15.0).clamp(0.0, 1.0);
    sys.set_volume(v);
    // Come su Android: a zero si passa in vibrazione, risalendo torna lo squillo
    if v <= 0.001 && sys.get_ringer() == 0 {
        sys.set_ringer(1);
        crate::feedback::vibrate(120);
    } else if v > 0.001 && dir > 0 && sys.get_ringer() != 0 {
        sys.set_ringer(0);
    }
    let (r, vol) = (sys.get_ringer(), v);
    apply_volumes(ui);
    show_hud(ui, st);
    let _ = slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
        remember("ringer", r.to_string());
        remember("volume", format!("{:.3}", vol));
    });
}

thread_local! {
    static SAVE_LATER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// Remember a setting (survives restart and power off). Saved to disk a
/// second later, so sliders write once and not at every step
pub fn remember(k: &str, v: String) {
    let Some(st) = shared() else { return };
    let Ok(mut s) = st.try_borrow_mut() else { return };
    if s.store.data.prefs.get(k) == Some(&v) {
        return;
    }
    s.store.data.prefs.insert(k.to_string(), v);
    drop(s);
    SAVE_LATER.with(|t| {
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(900), || {
            if let Some(st) = shared() {
                if let Ok(s) = st.try_borrow() {
                    s.store.save();
                }
            }
        });
        *t.borrow_mut() = Some(timer);
    });
}

/// Hardware backlight brightness set off the UI thread with latest-value coalescing
/// (matching sys_set_volume) so dragging the brightness slider stays locked at 60 FPS.
fn sys_set_brightness(v: f32) {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    static WANT: AtomicU32 = AtomicU32::new(0);
    static BUSY: AtomicBool = AtomicBool::new(false);
    WANT.store(v.to_bits(), Ordering::Relaxed);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::bg(|| {
        let mut done = u32::MAX;
        loop {
            let w = WANT.load(Ordering::Relaxed);
            if w == done {
                BUSY.store(false, Ordering::SeqCst);
                if WANT.load(Ordering::Relaxed) != done && !BUSY.swap(true, Ordering::SeqCst) {
                    continue;
                }
                return;
            }
            sys::set_brightness(f32::from_bits(w));
            done = w;
        }
    });
}

/// The hardware level, set in the background: amixer is a program, and
/// running it on every slider step made the slider lag. Only the latest
/// value is written, by one worker at a time
fn sys_set_volume(v: f32) {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    static WANT: AtomicU32 = AtomicU32::new(0);
    static BUSY: AtomicBool = AtomicBool::new(false);
    WANT.store(v.to_bits(), Ordering::Relaxed);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::bg(|| {
        let mut done = u32::MAX;
        loop {
            let w = WANT.load(Ordering::Relaxed);
            if w == done {
                BUSY.store(false, Ordering::SeqCst);
                // a value that came in while we were finishing
                if WANT.load(Ordering::Relaxed) != done && !BUSY.swap(true, Ordering::SeqCst) {
                    continue;
                }
                return;
            }
            sys::set_volume(f32::from_bits(w));
            done = w;
        }
    });
}

thread_local! {
    // the hardware level now: the louder of ring (when it rings) and media
    static HW_LEVEL: std::cell::Cell<f32> = const { std::cell::Cell::new(0.6) };
    static LIVE_AUDIO: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Two volumes like Android: ring and system sounds, and media. The
/// hardware is set to the louder one, each stream plays at its share of it
pub fn apply_volumes(ui: &AppWindow) {
    let sys = ui.global::<Sys>();
    // the hardware follows the media volume: the browser, Android and Linux
    // apps play straight through it, so with the ring volume higher their
    // sound stayed loud at the lowest media step (05/12). System sounds lift
    // it only while they play (play_system)
    let media = sys.get_media_volume();
    let hw = media;
    HW_LEVEL.with(|h| h.set(hw));
    if LIVE_AUDIO.with(|l| l.get()) {
        sys_set_volume(hw);
    }
    crate::player::set_media_gain(if hw > 0.001 { media / hw } else { 0.0 });
}

/// A system sound at volume v: the hardware goes up for it if needed, the
/// media level stays where it is
pub fn play_system(sound: crate::feedback::Sound, v: f32) {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.001 {
        return;
    }
    let mut hw = HW_LEVEL.with(|h| h.get());
    if v > hw {
        hw = v;
        HW_LEVEL.with(|h| h.set(hw));
        if LIVE_AUDIO.with(|l| l.get()) {
            sys_set_volume(hw);
        }
        if let Some(ui) = ui_handle() {
            let media = ui.global::<Sys>().get_media_volume();
            crate::player::set_media_gain(media / hw);
        }
        // back to the media level once the sound is over (a ringtone or an
        // alarm plays again every cycle and lifts it again)
        let raised = hw;
        slint::Timer::single_shot(std::time::Duration::from_millis(3000), move || {
            if HW_LEVEL.with(|h| (h.get() - raised).abs() < 0.0001) {
                if let Some(ui) = ui_handle() {
                    apply_volumes(&ui);
                }
            }
        });
    }
    crate::feedback::play(sound, v / hw);
}

/// Music, radio, a video or an app with sound in front: the volume keys
/// move the media volume and the panel shows its bar
fn media_active(ui: &AppWindow) -> bool {
    ui.global::<crate::Audio>().get_active() || ui.global::<Shell>().get_wl_app() || ui.global::<Files>().get_audio_active()
}

/// Tasti fisici: arrivano dal thread evdev tramite il ciclo eventi
/// Power and volume down: the screen as it is, with the apps on it, saved
/// in Pictures/Screenshots (Files > Images shows it at once)
pub fn take_screenshot(ui: &AppWindow) {
    ui.global::<Shell>().set_capturing(true);
    let shot = ui.window().take_snapshot();
    ui.global::<Shell>().set_capturing(false);
    let shot = match shot {
        Ok(b) => b,
        Err(e) => {
            eprintln!("cheip-shell: screenshot: {e}");
            toast(ui, "Couldn't take a screenshot");
            return;
        }
    };
    crate::feedback::vibrate(25);
    let flash = ui.global::<Shell>();
    flash.set_shot_flash(true);
    slint::Timer::single_shot(std::time::Duration::from_millis(160), || {
        if let Some(ui) = ui_handle() {
            ui.global::<Shell>().set_shot_flash(false);
        }
    });
    let dir = crate::files::home().join("Pictures/Screenshots");
    let name = format!("Screenshot_{}.png", Local::now().format("%Y%m%d_%H%M%S"));
    let path = dir.join(&name);
    let (w, h) = (shot.width(), shot.height());
    let bytes: Vec<u8> = shot.as_bytes().to_vec();
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(&dir);
        // the window is drawn without its alpha: opaque, as on the screen
        let mut px = bytes;
        for a in px.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
        let ok = image::RgbaImage::from_raw(w, h, px).map(|img| img.save_with_format(&path, image::ImageFormat::Png).is_ok()).unwrap_or(false);
        let _ = slint::invoke_from_event_loop(move || {
            let (Some(ui), Some(st)) = (ui_handle(), shared()) else { return };
            if !ok {
                toast(&ui, "Couldn't save the screenshot");
                return;
            }
            if let Ok(mut s) = st.try_borrow_mut() {
                post(&ui, &mut s, "files", "Screenshot saved", "In Pictures, Screenshots", crate::feedback::Sound::Lock);
            }
            crate::ctl_files::index(&ui, &st, true);
        });
    });
}

/// Restore backlight ONLY after Slint renders & flips the first awake frame
/// (~45 ms), preventing the brief black-backlight flash on double-tap/Power wake.
fn wake_backlight_after_frame(ui: &AppWindow, live: bool) {
    ui.window().request_redraw();
    let w = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(45), move || {
        let Some(ui) = w.upgrade() else { return };
        if ui.global::<Shell>().get_screen_off() {
            return;
        }
        if live {
            sys::set_screen(true);
        }
        crate::ctl_bright::screen_on();
    });
}

pub fn on_key(k: crate::keys::Key) {
    let (Some(ui), Some(st)) = (ui_handle(), shared()) else { return };
    let mut s = st.borrow_mut();
    match k {
        crate::keys::Key::Screenshot => {
            drop(s);
            take_screenshot(&ui);
        }
        crate::keys::Key::TouchUnlock => {
            ui.global::<Shell>().set_touch_locked(false);
            crate::keys::TOUCH_LOCKED.store(false, std::sync::atomic::Ordering::SeqCst);
            push_toggles(&ui, &s);
            drop(s);
            crate::feedback::vibrate(25);
            toast(&ui, "Touch unlocked");
        }
        crate::keys::Key::MediaNext => {
            drop(s);
            if ui.global::<crate::Audio>().get_active() {
                ui.global::<crate::Audio>().invoke_next();
                crate::feedback::vibrate(20);
            } else if ui.global::<Files>().get_audio_active() {
                ui.global::<Files>().invoke_track_next();
                crate::feedback::vibrate(20);
            }
        }
        crate::keys::Key::MediaPrev => {
            drop(s);
            if ui.global::<crate::Audio>().get_active() {
                ui.global::<crate::Audio>().invoke_prev();
                crate::feedback::vibrate(20);
            } else if ui.global::<Files>().get_audio_active() {
                ui.global::<Files>().invoke_track_prev();
                crate::feedback::vibrate(20);
            }
        }
        crate::keys::Key::VolumeUp => {
            if !s.screen_off && ui.global::<Sys>().get_ereader_mode() && !media_active(&ui) {
                drop(s);
                let k: SharedString = slint::platform::Key::PageUp.into();
                #[cfg(feature = "native")]
                if crate::ctl_wl::key(&ui, k.as_str()) {
                    return;
                }
                ui.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: k.clone() });
                ui.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: k });
                return;
            }
            volume_step(&ui, &mut s, 1);
        }
        crate::keys::Key::VolumeDown => {
            if !s.screen_off && ui.global::<Sys>().get_ereader_mode() && !media_active(&ui) {
                drop(s);
                let k: SharedString = slint::platform::Key::PageDown.into();
                #[cfg(feature = "native")]
                if crate::ctl_wl::key(&ui, k.as_str()) {
                    return;
                }
                ui.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: k.clone() });
                ui.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: k });
                return;
            }
            volume_step(&ui, &mut s, -1);
        }
        crate::keys::Key::Home => {
            // Screen off: wake it like a short press of power
            if s.screen_off {
                drop(s);
                on_key(crate::keys::Key::Power);
                return;
            }
            drop(s);
            let g = ui.global::<Shell>();
            g.set_controls_open(false);
            if g.get_app_open() {
                g.invoke_close_app();
            }
        }
        // Touch keys beside Home (Galaxy S4): they do not wake the screen,
        // a brush in the pocket must not turn it on
        crate::keys::Key::Back | crate::keys::Key::Recents => {
            if s.screen_off {
                return;
            }
            drop(s);
            if k == crate::keys::Key::Back { ui.invoke_hw_back() } else { ui.invoke_hw_recents() }
        }
        crate::keys::Key::PowerLong => {
            if s.ring_timer.is_some() {
                stop_ring(&mut s);
                return;
            }
            let was_off = s.screen_off;
            if s.screen_off {
                s.screen_off = false;
                crate::keys::SCREEN_IS_OFF.store(false, std::sync::atomic::Ordering::SeqCst);
                ui.global::<Shell>().set_screen_off(false);
                exit_aod(&ui);
                wake_backlight_after_frame(&ui, s.live);
            }
            let action = s.store.data.prefs.get("powerlong").cloned().unwrap_or_else(|| "menu".into());
            match action.as_str() {
                "torch" => {
                    let live = s.live;
                    drop(s);
                    crate::feedback::vibrate(30);
                    if live {
                        std::thread::spawn(|| { sys::helper(&["ui", "on"]); });
                    }
                    ui.global::<Sys>().invoke_toggle("torcia".into());
                }
                "camera" => {
                    let live = s.live;
                    drop(s);
                    crate::feedback::vibrate(30);
                    if live {
                        std::thread::spawn(|| { sys::helper(&["ui", "on"]); });
                    }
                    let g = ui.global::<Shell>();
                    g.invoke_unlock();
                    let w = ui.window().size().to_logical(ui.window().scale_factor());
                    g.invoke_open_app("camera".into(), w.width / 2.0 - 28.0, w.height / 2.0 - 28.0, 56.0);
                }
                "screenoff" => {
                    // long press while awake: same path as a short press
                    if !was_off {
                        s.screen_off = true;
                        crate::keys::SCREEN_IS_OFF.store(true, std::sync::atomic::Ordering::SeqCst);
                        ui.global::<Sys>().set_caffeine(false);
                        let live_now = s.live;
                        let g = ui.global::<Shell>();
                        crate::ctl_rec::stop(&ui);
                        crate::ctl_settings::hide_wifi_private(&ui);
                        g.set_controls_open(false);
                        g.set_screen(ScreenId::Lock);
                        g.set_power_menu(false);
                        g.set_screen_off(true);
                        if ui.global::<Sys>().get_snd_lock() && ui.global::<Sys>().get_ringer() == 0 {
                            play_system(crate::feedback::Sound::Lock, 0.4);
                        }
                        #[cfg(feature = "native")]
                        crate::ctl_wl::screen(&ui, false);
                        if live_now {
                            sys::set_screen(false);
                        }
                        std::thread::spawn(move || {
                            sys::helper(&["ui", "off"]);
                        });
                    }
                }
                _ => {
                    ui.global::<Shell>().set_power_menu(true);
                }
            }
        }
        crate::keys::Key::Power => {
            // Durante uno squillo il tasto accensione silenzia, come sui telefoni veri
            if s.ring_timer.is_some() {
                stop_ring(&mut s);
                return;
            }
            // Pressed twice quickly: the camera, from anywhere (Settings > Gestures)
            thread_local! { static LAST_POWER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }
            let now_ms = crate::keys::mono_ms();
            // a real double press: the second one between 90 and 650 ms after
            // the first (faster is a bounce of the same press, it opened the
            // camera on a single press)
            let gap = LAST_POWER.with(|l| if l.get() == 0 { u64::MAX } else { now_ms.saturating_sub(l.get()) });
            if gap < 90 {
                return;
            }
            LAST_POWER.with(|l| l.set(now_ms));
            let quick = gap < 650;
            // what it opens: Settings > Gestures (any app, the flashlight, or off)
            let target = {
                // off unless chosen in Settings > Gestures
                let label = s.store.data.prefs.get("powerapp").cloned()
                    .unwrap_or_else(|| if s.store.data.prefs.get("powercam").map(|v| v == "1").unwrap_or(false) { "Camera".into() } else { "Off".into() });
                crate::ctl_settings::shortcut_target(&ui, &label)
            };
            if quick && !target.is_empty() && s.call.is_none() {
                LAST_POWER.with(|l| l.set(0));
                s.screen_off = false;
                crate::keys::SCREEN_IS_OFF.store(false, std::sync::atomic::Ordering::SeqCst);
                crate::keys::touch_activity();
                let g = ui.global::<Shell>();
                g.set_screen_off(false);
                exit_aod(&ui);
                g.set_controls_open(false);
                wake_backlight_after_frame(&ui, s.live);
                if s.live {
                    std::thread::spawn(|| { sys::helper(&["ui", "on"]); });
                }
                drop(s);
                crate::feedback::vibrate(30);
                if target == "torcia" {
                    ui.global::<Sys>().invoke_toggle("torcia".into());
                    return;
                }
                // behind a PIN or pattern only the camera opens without it,
                // like on Android: other apps wait on the lock screen
                let secured = ui.global::<Sys>().get_lock_type() != 0 && g.get_screen() == crate::ScreenId::Lock;
                if secured && target != "camera" {
                    return;
                }
                g.invoke_unlock();
                if target == "torcia" {
                    ui.global::<Sys>().invoke_toggle("torcia".into());
                    return;
                }
                let w = ui.window().size().to_logical(ui.window().scale_factor());
                g.invoke_open_app(target.into(), w.width / 2.0 - 28.0, w.height / 2.0 - 28.0, 56.0);
                return;
            }
            // If Touch Lock is active, short Power press unlocks touch instead of turning off screen
            if !s.screen_off && ui.global::<Shell>().get_touch_locked() {
                ui.global::<Shell>().set_touch_locked(false);
                crate::keys::TOUCH_LOCKED.store(false, std::sync::atomic::Ordering::SeqCst);
                push_toggles(&ui, &s);
                drop(s);
                crate::feedback::vibrate(25);
                toast(&ui, "Touch unlocked");
                return;
            }
            if !s.screen_off && ui.global::<Shell>().get_standby_active() {
                drop(s);
                exit_standby(&ui);
                return;
            }
            if !s.screen_off && ui.global::<Shell>().get_screen_torch() {
                drop(s);
                set_screen_torch(&ui, false);
                return;
            }
            s.screen_off = !s.screen_off;
            crate::keys::SCREEN_IS_OFF.store(s.screen_off, std::sync::atomic::Ordering::SeqCst);
            if s.screen_off {
                // Auto-clear Caffeine on manual sleep so battery never drains accidentally in bag
                ui.global::<Sys>().set_caffeine(false);
            }
            if !s.screen_off {
                crate::keys::touch_activity();
                exit_aod(&ui);
            }
            let g = ui.global::<Shell>();
            if s.screen_off {
                crate::ctl_rec::stop(&ui);
                crate::ctl_settings::hide_wifi_private(&ui);
                g.set_controls_open(false);
                g.set_screen(ScreenId::Lock);
            }
            g.set_screen_off(s.screen_off);
            g.set_power_menu(false);
            // the lock tick when the screen goes off; the unlock tick plays on
            // the real unlock (swipe or PIN), not when the screen wakes
            if s.screen_off && ui.global::<Sys>().get_snd_lock() && ui.global::<Sys>().get_ringer() == 0 {
                play_system(crate::feedback::Sound::Lock, 0.4);
            }
            if s.screen_off {
                if ui.global::<Sys>().get_smart_aod() {
                    let live_now = s.live;
                    drop(s);
                    enter_aod(&ui, 15);
                    if live_now {
                        std::thread::spawn(|| {
                            sys::helper(&["ui", "off"]);
                        });
                    }
                    #[cfg(feature = "native")]
                    {
                        crate::ctl_wl::screen(&ui, false);
                        if live_now {
                            if let Some(st) = shared() {
                                if let Ok(s) = st.try_borrow() {
                                    let keep = standby_keep(&s);
                                    let keep_android = s.recents.iter().any(|r| r.android && keep.contains(&r.id));
                                    crate::ctl_wl::standby_enter(&keep, keep_android);
                                }
                            }
                            let t = slint::Timer::default();
                            t.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(60), standby_clean);
                            STANDBY.with(|x| *x.borrow_mut() = Some(t));
                        }
                    }
                    return;
                }
            }
            if s.screen_off {
                if s.live {
                    sys::set_screen(false);
                }
            } else {
                // Render the awake Lock Screen frame first, then illuminate backlight (~45ms)
                // so double-tap wake never flashes a black lit screen before the UI appears.
                wake_backlight_after_frame(&ui, s.live);
            }
            // CPU floor: responsive while the screen is on, idle when it is off
            let on = !s.screen_off;
            std::thread::spawn(move || {
                sys::helper(&["ui", if on { "on" } else { "off" }]);
            });
            // outside apps stop drawing while the screen is off
            #[cfg(feature = "native")]
            crate::ctl_wl::screen(&ui, !s.screen_off);
            #[cfg(feature = "native")]
            if s.screen_off && s.live {
                let keep = standby_keep(&s);
                let keep_android = s.recents.iter().any(|r| r.android && keep.contains(&r.id));
                crate::ctl_wl::standby_enter(&keep, keep_android);
            } else {
                crate::ctl_wl::standby_leave();
            }
            // standby: a minute later, close every app but the two kept
            if s.screen_off && s.live {
                let t = slint::Timer::default();
                t.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(60), standby_clean);
                STANDBY.with(|x| *x.borrow_mut() = Some(t));
            } else {
                STANDBY.with(|x| *x.borrow_mut() = None);
            }
        }
    }
}

thread_local! {
    static STANDBY: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// The other Android apps open in the recent apps, not kept awake: with
/// 738 MB only one Android app runs at a time
pub fn other_android_apps(app: &str) -> Vec<String> {
    let Some(st) = shared() else { return Vec::new() };
    let Ok(s) = st.try_borrow() else { return Vec::new() };
    let keep = standby_keep(&s);
    s.recents.iter().filter(|r| r.android && r.id != app && !keep.contains(&r.id)).map(|r| r.id.clone()).collect()
}

/// An Android app is kept awake in Settings > Battery (and is open)
pub fn kept_android() -> bool {
    let Some(st) = shared() else { return false };
    let Ok(s) = st.try_borrow() else { return false };
    let keep = standby_keep(&s);
    s.recents.iter().any(|r| r.android && keep.contains(&r.id))
}

/// The apps kept awake in standby (Settings > Battery), for other modules
pub fn standby_kept() -> Vec<String> {
    shared().and_then(|st| st.try_borrow().ok().map(|s| standby_keep(&s))).unwrap_or_default()
}

fn standby_keep(st: &State) -> Vec<String> {
    let mut v: Vec<String> = st.store.data.prefs.get("standby_keep").map(|v| v.split(',').filter(|x| !x.is_empty()).map(String::from).collect()).unwrap_or_default();
    for a in ["phone", "messages"] {
        if !v.iter().any(|x| x == a) {
            v.push(a.into());
        }
    }
    v
}

/// Screen off for a minute: apps closed (memory and battery), calls and
/// messages untouched (they live in the shell), the two chosen apps kept
fn standby_clean() {
    let (Some(ui), Some(st)) = (ui_handle(), shared()) else { return };
    let Ok(mut s) = st.try_borrow_mut() else { return };
    if !s.screen_off || s.call.is_some() || s.store.data.prefs.get("p_standby_clean").map(|v| v == "0").unwrap_or(false) {
        return;
    }
    let keep = standby_keep(&s);
    // an Android app still opening (Android starting): nothing is closed
    #[cfg(feature = "native")]
    if crate::ctl_wl::android_pending() {
        return;
    }
    #[cfg(feature = "native")]
    {
        let android: Vec<String> = s.recents.iter().filter(|r| r.android && !keep.contains(&r.id)).map(|r| r.id.clone()).collect();
        let keep_android = s.recents.iter().any(|r| r.android && keep.contains(&r.id));
        if !android.is_empty() || !keep_android {
            crate::ctl_wl::stop_android_apps(android, !keep_android);
        }
        for r in s.recents.iter().filter(|r| !r.android && !keep.contains(&r.id)) {
            crate::ctl_wl::kill_app(&r.id);
        }
    }
    s.recents.retain(|r| keep.contains(&r.id));
    push_recents(&ui, &s);
}

/// The apps that can be kept running in standby: the ones with a process
/// of their own (the browser, Android apps)
pub fn push_standby(ui: &AppWindow) {
    let Some(st) = shared() else { return };
    let Ok(s) = st.try_borrow() else { return };
    push_standby_from(ui, &s);
}

fn push_standby_from(ui: &AppWindow, s: &State) {
    let keep = standby_keep(s);
    // every app; Phone and Messages always on (calls and messages arrive)
    let v: Vec<crate::DetoxItem> = catalog()
        .into_iter()
        .map(|(id, name, _, _)| crate::DetoxItem { glyph: glyph(ui, &id), on: matches!(id.as_str(), "phone" | "messages") || keep.contains(&id), id: id.into(), name: name.into() })
        .collect();
    let names: Vec<String> = v.iter().filter(|a| a.on).map(|a| a.name.to_string()).collect();
    ui.global::<Sys>().set_standby_kept(names.join(", ").into());
    ui.global::<Sys>().set_standby_apps(slint::ModelRc::new(slint::VecModel::from(v)));
}

// ---------- refresh verso la UI ----------

thread_local! {
    static H24: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

static HW_STAMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static VBAT_HIST: std::sync::Mutex<std::collections::VecDeque<(u64, i32)>> = std::sync::Mutex::new(std::collections::VecDeque::new());
static UI_MAX_STALL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static UI_STALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Everything the Log app shows, read now (cheap sysfs and log files)
/// The Log app: a few fixed sections, each one card, so nothing jumps around
fn log_lines() -> Vec<LogSection> {
    let mut perf: Vec<String> = Vec::new();
    let mut battery: Vec<String> = Vec::new();
    let mut usb: Vec<String> = Vec::new();
    let mut wifi: Vec<String> = Vec::new();
    let mut other: Vec<String> = Vec::new();
    let diag = std::panic::catch_unwind(|| sys::diag_line(None)).unwrap_or_else(|_| "diagnostics failed".into());
    for item in diag.split(" | ") {
        let item = item.trim().to_string();
        if item.starts_with("cpu") || item.starts_with("load") || item.starts_with("shell") || item.starts_with("linuxkms") {
            perf.push(item);
        } else if item.starts_with("power") {
            battery.push(item);
        } else if item.starts_with("usb") {
            usb.push(item);
        } else if item.starts_with("net") || item.starts_with("rproc") {
            wifi.push(item);
        } else if !item.is_empty() {
            other.push(item);
        }
    }
    let stall = UI_MAX_STALL.swap(0, std::sync::atomic::Ordering::Relaxed);
    perf.push(format!("longest UI stall {stall} ms"));
    perf.push(format!("threads {}", sys::thread_cpu()));
    match sys::battery() {
        Some((b, ch)) => battery.insert(0, format!("{} {}", if b >= 0 { format!("{b}%") } else { "level unknown".into() }, if ch { "plugged in" } else { "on battery" })),
        None => battery.insert(0, "no reading".into()),
    }
    let tail = |path: &str, n: usize, out: &mut Vec<String>| {
        if let Ok(f) = std::fs::read_to_string(path) {
            let v: Vec<&str> = f.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
            out.extend(v.iter().skip(v.len().saturating_sub(n)).map(|l| l.to_string()));
        }
    };
    {
        // Is it really charging? The battery voltage over the last minutes says it
        let h = VBAT_HIST.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(a), Some(b)) = (h.iter().rev().nth(5.min(h.len().saturating_sub(1))), h.back()) {
            let mins = (b.0.saturating_sub(a.0) as f32 / 60.0).max(0.0);
            let d = b.1 - a.1;
            battery.push(format!(
                "battery voltage {} mV, {}{} mV in {:.0} min: {}",
                b.1, if d >= 0 { "+" } else { "" }, d, mins,
                if mins < 1.0 { "measuring" } else if d >= 4 { "charging" } else if d <= -4 { "draining" } else { "steady" }
            ));
        } else {
            battery.push("battery voltage: first reading in a minute".into());
        }
    }
    match sys::battery_current_ma() {
        Some(ma) => battery.push(format!(
            "battery current {:.0} mA ({}), level from the charge counter",
            ma.abs(),
            if ma > 5.0 { "draining" } else if ma < -5.0 { "charging" } else { "idle" }
        )),
        None => battery.push("charge counter: waiting for a reading on battery (unplug once)".into()),
    }
    tail("/var/log/cheip-charger.txt", 8, &mut battery);
    tail("/var/log/cheip-usb.txt", 12, &mut usb);
    tail("/var/log/cheip-firmware.txt", 14, &mut wifi);
    let mut kernel = Vec::new();
    tail("/var/log/cheip-smp.txt", 4, &mut kernel);
    let mut gpu = Vec::new();
    tail("/var/log/cheip-dsi.txt", 7, &mut gpu);
    tail("/var/log/cheip-gpu.txt", 40, &mut gpu);
    tail("/var/log/cheip-grow.txt", 2, &mut other);
    [("Battery & charging", battery), ("Performance", perf), ("GPU", gpu), ("Wi-Fi", wifi), ("USB", usb), ("Kernel", kernel), ("Other", other)]
        .into_iter()
        .map(|(t, v)| LogSection { title: t.into(), body: (if v.is_empty() { "nothing yet".to_string() } else { v.join("\n") }).into() })
        .collect()
}

/// First weekday of the month (0 = Monday) and number of days
fn month_shape(y: i32, m: u32) -> (i32, i32) {
    let first = NaiveDate::from_ymd_opt(y, m.clamp(1, 12), 1).unwrap_or_default();
    let next = if m >= 12 { NaiveDate::from_ymd_opt(y + 1, 1, 1) } else { NaiveDate::from_ymd_opt(y, m + 1, 1) }.unwrap_or_default();
    (first.weekday().num_days_from_monday() as i32, (next - first).num_days() as i32)
}

thread_local! {
    static LOG_MODEL: std::cell::RefCell<Option<std::rc::Rc<VecModel<LogSection>>>> = const { std::cell::RefCell::new(None) };
}

/// Updates the Log app in place: only the lines that changed are redrawn,
/// instead of rebuilding (and re-laying out) the whole list every few seconds
fn set_log(ui: &AppWindow, lines: Vec<LogSection>) {
    use slint::Model;
    LOG_MODEL.with(|m| {
        let mut m = m.borrow_mut();
        let vm = m.get_or_insert_with(|| {
            let vm = std::rc::Rc::new(VecModel::<LogSection>::default());
            ui.global::<Sys>().set_log_sections(ModelRc::from(vm.clone()));
            vm
        });
        for (i, l) in lines.iter().enumerate() {
            if i < vm.row_count() {
                if vm.row_data(i).as_ref() != Some(l) {
                    vm.set_row_data(i, l.clone());
                }
            } else {
                vm.push(l.clone());
            }
        }
        while vm.row_count() > lines.len() {
            vm.remove(vm.row_count() - 1);
        }
    });
}

pub fn push_clock_force(ui: &AppWindow) {
    LAST_MIN.with(|m| m.set(-1));
    push_clock(ui, Local::now().naive_local());
}

pub fn set_h24(on: bool) {
    H24.with(|h| h.set(on));
    LAST_MIN.with(|m| m.set(-1));
    if let Some(ui) = ui_handle() {
        push_clock(&ui, Local::now().naive_local());
    }
}

thread_local! {
    static LAST_MIN: std::cell::Cell<i64> = const { std::cell::Cell::new(-1) };
}

pub fn push_clock(ui: &AppWindow, now: NaiveDateTime) {
    // Redraw the clock texts only when the minute changes, not every second
    let key = now.and_utc().timestamp() / 60 + if H24.with(|h| h.get()) { 0 } else { 1 << 40 };
    if LAST_MIN.with(|m| m.replace(key)) == key {
        return;
    }
    let s = ui.global::<Sys>();
    let hour = if H24.with(|h| h.get()) { now.hour() } else { (now.hour() + 11) % 12 + 1 };
    s.set_time(format!("{:02}:{:02}", hour, now.minute()).into());
    s.set_hours(format!("{:02}", hour).into());
    s.set_minutes(format!("{:02}", now.minute()).into());
    s.set_date(cal::long_label(now.date()).into());
    // Settings > Date & time shows the current values
    s.set_dt(model(vec![now.year(), now.month() as i32, now.day() as i32, now.hour() as i32, now.minute() as i32]));
    // The date changed (midnight, or the time was just set): move the calendar to today
    if let Some(st) = shared() {
        if let Ok(mut st) = st.try_borrow_mut() {
            let today = now.date();
            if st.today != today {
                st.today = today;
                st.cal_year = today.year();
                st.cal_month = today.month();
                st.cal_sel = today.day();
                push_calendar(ui, &st);
            }
        }
    }
}

/// Hardware state read on a background thread: process spawns (waydroid,
/// mmcli) and sysfs scans never block the UI thread, which on the Lumia
/// has a single slow core to itself
#[derive(Clone, Default)]
pub struct Hw {
    pub battery: Option<(i32, bool)>,
    pub has_wifi: bool,
    pub wifi_connected: bool,
    pub wifi_level: i32,
    pub has_cell: bool,
    pub bt_connected: bool,
    pub diag: String,
    pub mem: (i32, i32),
    pub mem_android: i32,
    pub android: (bool, String),
    pub modem: Option<crate::modem::Status>,
    pub power: sys::PowerInfo,
    pub clocks: sys::ClockInfo,
    pub disk: (String, f32),
    pub cpu_temp: i32,
}

static HW: std::sync::Mutex<Option<Hw>> = std::sync::Mutex::new(None);
type Slow = (Option<(bool, String)>, Option<crate::modem::Status>);
static SLOW: std::sync::Mutex<Slow> = std::sync::Mutex::new((None, None));
static WEATHER_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WEATHER_CITY: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

// Wall time includes suspend. Never defer a low-battery warning or a charge gain.
fn gauge_level(old: i32, raw: i32, elapsed: Option<u64>) -> i32 {
    match elapsed {
        Some(dt) if dt < 300 && raw > 20 && raw < old => raw.max(old - (dt / 15) as i32),
        _ => raw,
    }
}

#[test]
fn gauge_handles_resume_and_low_battery() {
    assert_eq!(gauge_level(100, 85, Some(1)), 100);
    assert_eq!(gauge_level(100, 85, Some(15)), 99);
    assert_eq!(gauge_level(69, 100, Some(1)), 100);
    assert_eq!(gauge_level(100, 80, Some(3600)), 80);
    assert_eq!(gauge_level(40, 5, Some(1)), 5);
    assert_eq!(gauge_level(55, 47, None), 47);
}

/// Voltage-based level jumps with the load (screen on/off, CPU): average it and
/// never let it move against the charger state, so lock screen and home agree
fn smooth_battery(raw: Option<(i32, bool)>) -> Option<(i32, bool)> {
    if sys::has_hw_fuel_gauge() {
        use std::time::SystemTime;
        static LAST_HW: std::sync::Mutex<Option<(i32, SystemTime)>> = std::sync::Mutex::new(None);
        let (pct, ch) = raw?;
        let now = SystemTime::now();
        let mut last = LAST_HW.lock().unwrap_or_else(|e| e.into_inner());
        let shown = match *last {
            Some((old, t)) => gauge_level(old, pct, now.duration_since(t).ok().map(|d| d.as_secs())),
            None => pct,
        };
        // Keep the time anchor while waiting for a correction, even at 1 Hz.
        if shown == pct || last.as_ref().is_none_or(|(v, _)| *v != shown) {
            *last = Some((shown, now));
        }
        return Some((shown, ch));
    }
    // Voltage-only fallback (Lumia 735 without BMS driver): average load jumps.
    static LAST: std::sync::Mutex<Option<(f32, web_time::Instant)>> = std::sync::Mutex::new(None);
    let (pct, ch) = raw?;
    if pct < 0 {
        return Some((pct, ch));
    }
    let now = web_time::Instant::now();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let v = match *last {
        Some((prev, t)) => {
            let mins = now.duration_since(t).as_secs_f32() / 60.0;
            let target = pct as f32;
            if ch {
                // Charging: only up, at most 1% per minute
                prev.max(prev + (target - prev).clamp(0.0, mins))
            } else {
                // On battery: only down, at most 2% per minute
                prev.min(prev - (prev - target).clamp(0.0, mins * 2.0))
            }
        }
        None => pct as f32,
    };
    *last = Some((v, now));
    Some((v.round().clamp(0.0, 100.0) as i32, ch))
}

/// New memory reading from outside the hardware poll (an app was closed):
/// the cached snapshot follows, so the next poll doesn't show the old value
pub fn set_hw_mem(used: i32, total: i32) {
    if let Some(h) = HW.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        h.mem = (used, total);
    }
}

pub fn hw_snapshot() -> Option<Hw> {
    HW.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn read_hw(last_ticks: &mut Option<u64>, secs: f32, waydroid_tick: bool, prev: &Option<Hw>) -> Hw {
    let now = sys::self_ticks();
    let cpu = match (now, *last_ticks) {
        (Some(a), Some(b)) => Some((a.saturating_sub(b)) as f32 / secs),
        _ => None,
    };
    *last_ticks = now;
    let (used, total) = sys::memory();
    let _ = (waydroid_tick, prev);
    // Slow probes (waydroid is a Python program, mmcli can wait on D-Bus) live
    // in their own thread: battery and the rest never wait for them
    let (android, modem) = SLOW.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let android = android.unwrap_or((false, "Checking".into()));
    let mem_android = if android.0 { sys::android_memory().min(used) } else { 0 };
    Hw {
        battery: smooth_battery(sys::battery()),
        has_wifi: sys::has_wifi(),
        wifi_connected: sys::wifi_connected(),
        wifi_level: if sys::wifi_connected() { sys::wifi_level() } else { 0 },
        has_cell: sys::has_cell(),
        bt_connected: sys::bt_connected(),
        diag: sys::diag_line(cpu),
        mem: (used, total),
        mem_android,
        android,
        modem,
        power: sys::power_info(),
        clocks: sys::clock_info(),
        disk: disk_usage(),
        cpu_temp: sys::cpu_temp_c(),
    }
}

#[cfg(not(feature = "native"))]
fn disk_usage() -> (String, f32) { (String::new(), 0.0) }

#[cfg(feature = "native")]
fn disk_usage() -> (String, f32) {
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    let path = std::ffi::CString::new("/").unwrap();
    if unsafe { libc::statvfs(path.as_ptr(), &mut st) } != 0 {
        return (String::new(), 0.0);
    }
    let total = st.f_blocks as f64 * st.f_frsize as f64;
    let free = st.f_bavail as f64 * st.f_frsize as f64;
    let gb = |b: f64| b / 1_073_741_824.0;
    (format!("{:.1} / {:.1} GB", gb(total - free), gb(total)), ((total - free) / total.max(1.0)) as f32)
}

fn android_ready() -> bool {
    #[cfg(feature = "native")]
    return crate::ctl_wl::android_ready();
    #[cfg(not(feature = "native"))]
    false
}

/// Android being downloaded and set up: a line for Settings
fn android_setup_progress() -> Option<String> {
    let log = std::fs::read_to_string("/run/cheip-android-setup.log").ok()?;
    if let Some(l) = log.lines().rev().find(|l| l.starts_with("cheip-exit")) {
        return if l.trim() == "cheip-exit 0" { None } else { Some("Set up failed, check the Wi-Fi and try again".into()) };
    }
    if log.lines().last().is_some_and(|l| l.starts_with("Unpacking ")) {
        return Some("Setting up Android…".into());
    }
    // waydroid prints "[Downloading] 123.45 MB/567.89 MB ..." only on a
    // terminal; in the background log it prints nothing, so count the bytes
    // already in its download cache (0.4.90 showed no progress at all)
    let Some(last) = log.split(['\r', '\n']).rev().find(|l| l.contains("MB/")) else {
        let got: u64 = std::fs::read_dir("/var/lib/waydroid/cache_http")
            .map(|d| d.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
            .unwrap_or(0);
        return Some(if got > 0 {
            format!("Downloading Android: {} MB so far", got / 1_048_576)
        } else {
            "Setting up Android…".into()
        });
    };
    let nums: Vec<f32> = last
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter_map(|x| x.parse().ok())
        .collect();
    match nums.as_slice() {
        [a, b, ..] if *b > 0.0 => Some(format!("Downloading Android: {:.0} of {:.0} MB", a, b)),
        _ => Some("Setting up Android…".into()),
    }
}

/// A phase set by an action (starting, stopping, downloading) wins over
/// the 30 second reading until the action ends
static ANDROID_PHASE: std::sync::Mutex<Option<(String, f32, String)>> = std::sync::Mutex::new(None);

fn android_phase(ui: &AppWindow, phase: &str, p: f32, text: &str) {
    *ANDROID_PHASE.lock().unwrap_or_else(|e| e.into_inner()) = if phase.is_empty() { None } else { Some((phase.into(), p, text.into())) };
    if !phase.is_empty() {
        let s = ui.global::<Sys>();
        s.set_android_phase(phase.into());
        s.set_android_progress(p);
        s.set_android_state(text.into());
    }
}

fn android_phase_any(phase: &str, p: f32, text: &str) {
    let (phase, text) = (phase.to_string(), text.to_string());
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui_handle() {
            android_phase(&ui, &phase, p, &text);
        }
    });
}

/// Read Android's state now (after an action), not in 30 seconds
fn refresh_android_now() {
    crate::bg(|| {
        android_slow_round();
        let _ = slint::invoke_from_event_loop(|| {
            if let Some(ui) = ui_handle() {
                push_hw(&ui);
            }
        });
    });
}

/// While Android downloads and installs: progress every 3 seconds, in
/// Settings and in a notification
fn android_setup_watch() {
    let t = std::time::Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let log = std::fs::read_to_string("/run/cheip-android-setup.log").unwrap_or_default();
        if let Some(l) = log.lines().rev().find(|l| l.starts_with("cheip-exit")) {
            if l.trim() == "cheip-exit 0" {
                work_notif("android-setup", "settings", "Android", "Set up. Open an Android app or the Store", None);
                toast_any("Android is set up");
            } else {
                work_notif("android-setup", "settings", "Android", "Set up failed. Check the Wi-Fi and tap Set up again", None);
                toast_any("Android set up failed");
            }
            android_phase_any("", -1.0, "");
            refresh_android_now();
            return;
        }
        let text = android_setup_progress().unwrap_or_else(|| "Setting up Android…".into());
        let p = text
            .strip_prefix("Downloading Android: ")
            .and_then(|r| {
                let n: Vec<f32> = r.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter_map(|x| x.parse().ok()).collect();
                (n.len() >= 2 && n[1] > 0.0).then(|| n[0] / n[1])
            })
            .unwrap_or(-1.0);
        let phase = if text.starts_with("Downloading") { "download" } else { "setup" };
        work_notif("android-setup", "settings", "Android", &text, Some(if p >= 0.0 { p } else { 0.0 }));
        android_phase_any(phase, p, &text.replace("Downloading Android: ", ""));
        if t.elapsed() > std::time::Duration::from_secs(3 * 3600) {
            return;
        }
    }
}

fn android_slow_round() {
    let android = if !sys::waydroid_installed() {
        (false, "Waydroid not installed".to_string())
    } else if let Some(p) = android_setup_progress() {
        (false, p)
    } else if !android_ready() {
        (false, "Download over Wi-Fi. Leave several GB free for setup.".to_string())
    } else if sys::waydroid_running() {
        (true, "Running. It suspends after 2 minutes with no Android apps".to_string())
    } else {
        (false, "Suspended. It starts by itself when you open an Android app".to_string())
    };
    SLOW.lock().unwrap_or_else(|e| e.into_inner()).0 = Some(android);
}

/// Starts the background reader (call once, on the phone)
pub fn start_hw_thread() {
    let _ = std::thread::Builder::new().name("hw-slow".into()).spawn(|| loop {
        let _ = std::panic::catch_unwind(slow_round);
        std::thread::sleep(std::time::Duration::from_secs(30));
    });
    fn slow_round() {
        android_slow_round();
    }
    // the modem on its own, often: the SIM PIN screen must come up right
    // after the start, not half a minute later
    let _ = std::thread::Builder::new().name("modem".into()).spawn(|| loop {
        if let Ok(modem) = std::panic::catch_unwind(crate::modem::status) {
            let _ = std::panic::catch_unwind(|| crate::modem::keep_up(&modem));
            SLOW.lock().unwrap_or_else(|e| e.into_inner()).1 = Some(modem);
        }
        std::thread::sleep(std::time::Duration::from_secs(6));
    });
    let _ = std::thread::Builder::new().name("hw-reader".into()).spawn(|| {
        let mut ticks = None;
        let mut n: u32 = 0;
        loop {
            let prev = hw_snapshot();
            // A panic in one reading must not stop the battery and the rest
            let Ok(hw) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_hw(&mut ticks, 5.0, n % 6 == 0, &prev))) else {
                std::thread::sleep(std::time::Duration::from_secs(5));
                continue;
            };
            // Battery voltage history: one sample a minute, for the charging trend in the Log
            if n % 12 == 0 {
                if let Some(mv) = sys::vbat_mv() {
                    let mut h = VBAT_HIST.lock().unwrap_or_else(|e| e.into_inner());
                    h.push_back((crate::keys::mono_secs(), mv));
                    while h.len() > 30 { h.pop_front(); }
                }
            }
            *HW.lock().unwrap_or_else(|e| e.into_inner()) = Some(hw);
            HW_STAMP.store(crate::keys::mono_secs(), std::sync::atomic::Ordering::Relaxed);
            n += 1;
            // screen off: a reading every 30 s is plenty and lets the CPU sleep
            let off = std::path::Path::new("/run/cheip-screen-off").exists();
            std::thread::sleep(std::time::Duration::from_secs(if off { 30 } else { 5 }));
        }
    });
}

thread_local! {
    static PREV_CHARGING: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static LOW_WARNED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BAT_FULL_WARNED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CHARGE_TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
    pub static HAS_AUDIO: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Charger cable state from a fast watcher (0 unknown, 1 unplugged, 2 plugged):
/// the battery reading comes every 5 s, the cable must react at once
static PLUGGED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn plugged_now() -> Option<bool> {
    match PLUGGED.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// A computer at the other end of the cable (the USB gadget is configured)
static USB_HOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn usb_host_now() -> bool {
    std::fs::read_dir("/sys/class/udc")
        .ok()
        .and_then(|mut d| d.next())
        .and_then(|e| e.ok())
        .and_then(|e| std::fs::read_to_string(e.path().join("state")).ok())
        .map(|s| s.trim() == "configured")
        .unwrap_or(false)
}

pub fn start_plug_watch() {
    let _ = std::thread::Builder::new().name("plug-watch".into()).spawn(|| {
        let mut n = 0u32;
        loop {
            if let Some(on) = sys::charger_online() {
                PLUGGED.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
            }
            if n % 8 == 0 {
                USB_HOST.store(usb_host_now(), std::sync::atomic::Ordering::Relaxed);
            }
            n = n.wrapping_add(1);
            // screen off: a look a second is enough, the CPU can sleep
            let off = std::path::Path::new("/run/cheip-screen-off").exists();
            std::thread::sleep(std::time::Duration::from_millis(if off { 1000 } else { 250 }));
        }
    });
}

thread_local! {
    static PREV_HOST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Plugged into a computer: say how to see the files from there (as Android
/// does), once per connection
fn check_usb_host(ui: &AppWindow) {
    let host = USB_HOST.load(std::sync::atomic::Ordering::Relaxed);
    if PREV_HOST.with(|p| p.replace(host)) == host || !host {
        return;
    }
    let Some(st) = shared() else { return };
    let Ok(mut s) = st.try_borrow_mut() else { return };
    let on = s.store.data.prefs.get("usb_files").map(|v| v == "1").unwrap_or(false);
    let text = if on { "File transfer on: open Cheip OS on the computer" } else { "Charging. Tap to turn on File transfer" };
    s.notify("usb", "Connected to a computer", text);
    push_notifs(ui, &s);
}

/// File transfer over the cable on or off (Settings > Connected devices)
pub fn set_usb_files(ui: &AppWindow, on: bool) {
    if let Some(st) = shared() {
        if let Ok(mut s) = st.try_borrow_mut() {
            s.store.data.prefs.insert("usb_files".into(), if on { "1" } else { "0" }.into());
            s.store.save();
        }
    }
    toast(ui, if on { "Turning on file transfer…" } else { "File transfer off" });
    crate::bg(move || {
        let ok = sys::helper(&["usb", "files", if on { "on" } else { "off" }]);
        eprintln!("usb: file transfer {} -> {}", if on { "on" } else { "off" }, if ok { "ok" } else { "failed" });
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            if on {
                toast(&ui, if ok { crate::system::dev_str("File transfer on: the computer sees the phone") } else { "File transfer could not start. Try the cable again" });
            }
            if !ok && on {
                if let Some(st) = shared() {
                    if let Ok(mut s) = st.try_borrow_mut() {
                        s.store.data.prefs.insert("usb_files".into(), "0".into());
                        s.store.save();
                    }
                }
                crate::ctl_settings::refresh(&ui);
            }
        });
    });
}

/// Every 250 ms on the UI thread: the cable was just plugged in or out
fn check_plug(ui: &AppWindow) {
    check_usb_host(ui);
    let Some(ch) = plugged_now() else { return };
    if PREV_CHARGING.with(|p| p.get()) == Some(ch) {
        return;
    }
    let s = ui.global::<Sys>();
    s.set_charging(ch);
    plug_changed(ui, ch);
}

fn plug_changed(ui: &AppWindow, ch: bool) {
    let s = ui.global::<Sys>();
    {
        // Charger plugged in: short rising sound
        let prev = PREV_CHARGING.with(|p| p.get());
        if prev == Some(true) && !ch {
            BAT_FULL_WARNED.with(|w| w.set(false));
            crate::ctl_battery::unplugged();
            if s.get_snd_charge() && s.get_ringer() == 0 && HAS_AUDIO.with(|a| a.get()) {
                play_system(crate::feedback::Sound::Unplug, s.get_volume().max(0.3));
            }
            if ui.global::<Shell>().get_screen_off() && ui.global::<Shell>().get_aod_visible() {
                enter_aod(ui, 10);
            }
            // Unplugged: a StandBy desk clock/photo frame ends, the normal timeout resumes
            if ui.global::<Shell>().get_standby_active() {
                exit_standby(ui);
            }
        }
        if PREV_CHARGING.with(|p| p.replace(Some(ch))) == Some(false) && ch {
            // Always a buzz, so the plug is felt even in silent mode
            crate::feedback::vibrate(150);
            if s.get_snd_charge() && s.get_ringer() == 0 && HAS_AUDIO.with(|a| a.get()) {
                play_system(crate::feedback::Sound::Charge, s.get_volume().max(0.3));
            }
            // Wake the screen for a moment (even from off) and show the charging animation
            let shell = ui.global::<Shell>();
            let was_off = shell.get_screen_off();
            exit_aod(ui);
            shell.set_screen_off(false);
            shell.set_charge_anim(true);
            let t = slint::Timer::default();
            t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(2600), move || {
                if let Some(ui) = ui_handle() {
                    let shell = ui.global::<Shell>();
                    shell.set_charge_anim(false);
                    if was_off {
                        shell.set_screen_off(true);
                        shell.set_wl_kb(false);
                        if ui.global::<Sys>().get_smart_aod() {
                            enter_aod(&ui, 15);
                        }
                    }
                }
            });
            CHARGE_TIMER.with(|c| *c.borrow_mut() = Some(t));
        }
    }
}

fn dur_text(h: f64) -> String {
    let m = (h * 60.0).round() as i64;
    if m < 60 {
        format!("{m} min")
    } else if m < 600 {
        format!("{} h {} min", m / 60, m % 60)
    } else {
        format!("{} h", m / 60)
    }
}

thread_local! {
    /// Battery Saver turned on by the automatic threshold (off again on charge)
    static AUTO_SAVER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Battery Saver on or off, everywhere: quick setting, Battery page, helper
pub fn set_saver(ui: &AppWindow, on: bool) {
    let Some(st) = shared() else { return };
    let Ok(mut s) = st.try_borrow_mut() else { return };
    if let Some(t) = s.toggles.iter_mut().find(|t| t.id == "eco") {
        if t.on == on {
            return;
        }
        t.on = on;
    }
    if s.live {
        let arg = if on { "on" } else { "off" };
        std::thread::spawn(move || {
            sys::helper(&["saver", arg]);
            let _ = slint::invoke_from_event_loop(|| {
                if let Some(ui) = ui_handle() {
                    refresh_hw_now(&ui);
                    crate::ctl_settings::refresh(&ui);
                }
            });
        });
    }
    push_toggles(ui, &s);
    drop(s);
    let g = ui.global::<Sys>();
    g.set_eco_on(on);
    // the System page says it at once, with this phone's numbers
    if on {
        let (n, total, _) = crate::system::saver_plan();
        g.set_cores(format!("{n} of {total} on, Battery Saver").into());
    }
    crate::ctl_settings::refresh(ui);
}

fn clock_texts(ui: &AppWindow, c: &crate::system::ClockInfo) {
    let s = ui.global::<Sys>();
    let saver = s.get_eco_on();
    let mhz = |m: i32| if m >= 1000 { format!("{:.2} GHz", m as f32 / 1000.0) } else { format!("{m} MHz") };
    s.set_cores(if saver {
        format!("{} of {} on, Battery Saver", c.cores_online, c.cores_total)
    } else {
        format!("{} of {} on", c.cores_online, c.cores_total)
    }.into());
    s.set_cpu_clock(if c.cpu_max_mhz > 0 { format!("{} now, top {}", mhz(c.cpu_mhz), mhz(c.cpu_max_mhz)) } else { "Not reported".into() }.into());
    s.set_gpu_clock(match (c.gpu_mhz, c.gpu_max_mhz) {
        (Some(cur), Some(max)) => format!("{} now, top {}", mhz(cur), mhz(max)),
        (Some(cur), None) => format!("{} now", mhz(cur)),
        _ => "Not reported by the driver".into(),
    }.into());
    s.set_swap_used(c.swap_used_mb);
    s.set_swap_total(c.swap_total_mb);
}

/// Clocks, cores and memory read again right now (after the speed, Battery
/// Saver or RAM boost changed), and the cached readings follow: the next
/// poll no longer puts the old numbers back
pub fn refresh_hw_now(ui: &AppWindow) {
    let c = sys::clock_info();
    if let Some(h) = HW.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        h.clocks = c.clone();
        h.mem = sys::memory();
    }
    clock_texts(ui, &c);
    let (u, t) = sys::memory();
    ui.global::<Sys>().set_mem_used(u);
    ui.global::<Sys>().set_mem_total(t);
}

/// Battery page numbers, System page clocks, automatic Battery Saver
fn push_power(ui: &AppWindow, hw: &Hw) {
    let s = ui.global::<Sys>();
    let p = &hw.power;
    let level = hw.battery.map(|b| b.0).unwrap_or(-1);
    let ch = hw.battery.map(|b| b.1).unwrap_or(false);
    let time = match (p.mah, p.ma) {
        (Some(mah), Some(ma)) if ch && ma < -30.0 => {
            let left = (p.capacity_mah - mah).max(0.0);
            if level >= 100 { "Charged".to_string() } else { format!("Full in about {}", dur_text(left / -ma * 1.1)) }
        }
        (Some(mah), Some(ma)) if !ch && ma > 10.0 => format!("About {} left", dur_text(mah / ma)),
        _ if ch && level >= 100 => "Charged".to_string(),
        _ if level >= 0 => "Estimating, it takes a few minutes".to_string(),
        _ => String::new(),
    };
    s.set_bat_time(time.into());
    s.set_bat_current(match p.ma {
        _ if p.current_now.is_some() => p.current_now_summary(),
        Some(ma) if ma < -5.0 => format!("Charging at {:.0} mA", -ma),
        Some(ma) => format!("Using {:.0} mA", ma.max(0.0)),
        None => String::new(),
    }.into());
    s.set_bat_health(p.health_summary().into());
    s.set_bat_cycles(p.cycles_summary().into());
    s.set_bat_status(p.status_summary().into());
    s.set_bat_voltage(p.voltage_now_summary().into());
    s.set_bat_ocv(p.voltage_ocv_summary().into());
    s.set_bat_temp(p.temp_summary().into());
    s.set_bat_charge(p.charge_now_summary().into());
    s.set_bat_full(p.charge_full_summary().into());
    s.set_bat_design(p.design_summary().into());
    s.set_bat_charge_type(p.charge_type_summary().into());
    s.set_bat_technology(p.technology_summary().into());
    clock_texts(ui, &hw.clocks);
    let saver = s.get_eco_on();
    // the System page shows the clocks live; the Battery page its app list
    match ui.global::<Settings>().get_page().as_str() {
        "system" => crate::ctl_settings::refresh(ui),
        "battery" => {
            push_standby(ui);
            crate::ctl_battery::push(ui);
        }
        _ => {}
    }
    // automatic Battery Saver
    let auto = s.get_saver_auto();
    if level >= 0 {
        if !ch && auto > 0 && level <= auto && !saver && !AUTO_SAVER.with(|a| a.get()) {
            AUTO_SAVER.with(|a| a.set(true));
            set_saver(ui, true);
            toast(ui, &format!("Battery Saver on: battery at {level}%"));
        } else if ch && AUTO_SAVER.with(|a| a.replace(false)) && saver {
            set_saver(ui, false);
            toast(ui, "Charging: Battery Saver off");
        }
    }
}

/// Right after a change (RAM boost): swap read now, not at the next reading
pub fn refresh_hw(ui: &AppWindow) {
    let (zu, zt, fu, ft) = crate::system::swap_parts();
    let s = ui.global::<Sys>();
    s.set_swap_total((zt + ft) as i32);
    s.set_swap_used((zu + fu) as i32);
}

fn push_hw(ui: &AppWindow) {
    let Some(mut hw) = hw_snapshot() else { return };
    let s = ui.global::<Sys>();
    // The fast cable watcher wins over the slower battery reading
    if let (Some(b), Some(fast)) = (hw.battery.as_mut(), plugged_now()) {
        b.1 = fast;
    }
    if let Some((_, ch)) = hw.battery {
        plug_changed(ui, ch);
    }
    if let Some((level, ch)) = hw.battery.filter(|b| b.0 >= 0) {
        let warn = s.get_low_warn().clamp(5, 50);
        if ch || level > warn + 5 {
            LOW_WARNED.with(|w| w.set(false));
            // The "Battery low" card goes away once charging (it kept showing
            // the old 5% in the shade and on the lock screen)
            if let Some(st) = shared() {
                if let Ok(mut st) = st.try_borrow_mut() {
                    let n = st.notifs.len();
                    st.notifs.retain(|x| x.app.as_str() != "Battery low");
                    if st.notifs.len() != n {
                        push_notifs(ui, &st);
                    }
                }
            }
        } else if level <= warn && !LOW_WARNED.with(|w| w.replace(true)) {
            if let Some(st) = shared() {
                if let Ok(mut st) = st.try_borrow_mut() {
                    let snd = if s.get_snd_lowbat() { crate::feedback::Sound::LowBattery } else { crate::feedback::Sound::Notification };
                    post(ui, &mut st, "settings", "Battery low", &format!("{level}% left. Connect the charger."), snd);
                }
            }
        }
        if ch && s.get_charge_alert() {
            let lim = s.get_charge_limit();
            let target = if lim > 0 { lim } else { 100 };
            if level >= target && !BAT_FULL_WARNED.with(|w| w.replace(true)) {
                let msg = if lim > 0 { format!("Reached the {lim}% charge limit. Unplug the charger to protect the battery.") } else { "Charged to 100%. Unplug the charger to protect the battery.".to_string() };
                if let Some(st) = shared() {
                    if let Ok(mut st) = st.try_borrow_mut() {
                        post(ui, &mut st, "settings", "Battery full", &msg, crate::feedback::Sound::Notification);
                    }
                }
            }
        }
    }
    match hw.battery {
        Some((b, ch)) if b >= 0 => {
            s.set_has_battery(true);
            s.set_battery(b);
            s.set_charging(ch);
        }
        // Charger known, level unknown (no voltage reading yet)
        Some((_, ch)) => {
            s.set_has_battery(false);
            s.set_charging(ch);
        }
        None => s.set_has_battery(false),
    }
    s.set_has_wifi(hw.has_wifi);
    let blocked = crate::radios::blocked();
    s.set_bt_connected(!blocked && hw.bt_connected);
    // bars from the modem's signal (0..100) and its access technology
    if let Some(m) = hw.modem.as_ref().filter(|m| !blocked && m.registered()) {
        s.set_cell_bars(((m.signal.clamp(0, 100) + 12) / 25).min(4));
        let t = m.tech.to_lowercase();
        s.set_cell_tech(
            if t.contains("5g") { "5G" }
            else if t.contains("lte") { "4G" }
            else if t.contains("hspa") || t.contains("umts") || t.contains("evdo") { "3G" }
            else if t.contains("edge") || t.contains("gprs") || t.contains("gsm") { "2G" }
            else { "" }
            .into(),
        );
    } else {
        s.set_cell_bars(0);
        s.set_cell_tech("".into());
    }
    let was_wifi_conn = s.get_wifi_connected();
    let now_wifi_conn = !blocked && hw.has_wifi && hw.wifi_connected;
    s.set_wifi_connected(now_wifi_conn);
    s.set_wifi_level(hw.wifi_level);
    // Automatic NTP time sync immediately when Wi-Fi connects (fixes 1975 RTC reset on boot)
    if now_wifi_conn && !was_wifi_conn {
        let auto_time = shared()
            .and_then(|st| st.try_borrow().ok().map(|s| s.live && s.store.data.prefs.get("autotime").map(|v| v != "0").unwrap_or(true)))
            .unwrap_or(false);
        if auto_time {
            let w = ui.as_weak();
            std::thread::spawn(move || {
                if sys::helper(&["autotime", "sync"]) {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            push_clock_force(&ui);
                        }
                    });
                }
            });
        }
    }
    s.set_disk_used(hw.disk.0.clone().into());
    s.set_disk_frac(hw.disk.1);
    push_power(ui, &hw);
    // no bars without a SIM (nor before the modem is up); show bars whenever
    // ModemManager reports a live SIM even if packet data netdev isn't up yet.
    let sim_in = hw.modem.as_ref().map(|m| m.present && m.failed != "sim-missing").unwrap_or(false);
    s.set_has_cell(!blocked && sim_in);
    s.set_diag(hw.diag.clone().into());
    let mut lines: Vec<SharedString> = hw.diag.split(" | ").map(|l| l.into()).collect();
    if let Ok(k) = std::fs::read_to_string("/var/log/cheip-smp.txt") {
        if !k.trim().is_empty() {
            lines.push(format!("kernel: {}", k.trim()).into());
        }
    }
    if let Ok(f) = std::fs::read_to_string("/var/log/cheip-firmware.txt") {
        for l in f.lines().filter(|l| !l.trim().is_empty()).take(30) {
            lines.push(format!("wifi: {l}").into());
        }
    }
    if let Ok(g) = std::fs::read_to_string("/var/log/cheip-grow.txt") {
        if let Some(l) = g.lines().last() {
            lines.push(format!("storage grow: {l}").into());
        }
    }
    s.set_mem_used(hw.mem.0);
    s.set_mem_total(hw.mem.1);
    s.set_cpu_temp(hw.cpu_temp);
    crate::ctl_mem::pressure(hw.mem.0, hw.mem.1);
    #[cfg(feature = "native")]
    crate::ctl_wl::gpu_pressure();
    // the helper's screen flag must match the screen: an "off" that finished
    // after a quick "on" left it set with the screen on, and Wi-Fi power save
    // (and the screen-off CPU cap) stayed on: pages stopped loading (05/12)
    {
        let off = ui.global::<Shell>().get_screen_off();
        let flag = std::path::Path::new("/run/cheip-screen-off").exists();
        if off != flag {
            std::thread::spawn(move || {
                sys::helper(&["ui", if off { "off" } else { "on" }]);
            });
        }
    }
    // On the CPU renderer after quick restarts: with the screen off and
    // nothing playing, one try per boot to come back on the GPU (the user
    // sees nothing, the next unlock is at 60 fps again)
    #[cfg(feature = "native")]
    if ui.global::<Shell>().get_screen_off()
        && std::env::var_os("CHEIP_FORCE_SW").is_some()
        && !ui.global::<Audio>().get_active()
        && !ui.global::<Phone>().get_in_call()
    {
        let run = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).filter(|d| d.is_dir()).unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
        let tried = run.join("gpu-ui-retried");
        if !tried.exists() {
            let _ = std::fs::write(&tried, "1");
            eprintln!("renderer: back to the GPU while the screen is off");
            if let Some(st) = shared() {
                if let Ok(st) = st.try_borrow() {
                    st.store.save_sync();
                }
            }
            planned_restart();
        }
    }
    s.set_mem_android(hw.mem_android);
    {
        // swap counted with the RAM on the recent apps bar and the widgets
        let (zu, zt, fu, ft) = crate::system::swap_parts();
        s.set_swap_total((zt + ft) as i32);
        s.set_swap_used((zu + fu) as i32);
    }
    s.set_android_running(hw.android.0);
    // the Android quick setting follows Android itself
    if let Some(st) = shared() {
        if let Ok(mut st) = st.try_borrow_mut() {
            let on = hw.android.0;
            if let Some(t) = st.toggles.iter_mut().find(|t| t.id == "android") {
                if t.on != on {
                    t.on = on;
                    push_toggles(ui, &st);
                }
            }
        }
    }
    s.set_android_ready(android_ready());
    match ANDROID_PHASE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        Some((phase, p, text)) => {
            s.set_android_phase(phase.into());
            s.set_android_progress(p);
            s.set_android_state(text.into());
        }
        None => {
            let st = &hw.android.1;
            let phase = if !android_ready() {
                if st.starts_with("Downloading") { "download" } else if st.starts_with("Setting") { "setup" } else if st.contains("failed") { "failed" } else { "none" }
            } else if hw.android.0 {
                "running"
            } else {
                "suspended"
            };
            s.set_android_phase(phase.into());
            s.set_android_progress(-1.0);
            s.set_android_state(st.replace("Downloading Android: ", "").into());
        }
    }
}

/// The quick settings tiles in the order chosen (pref "qs_tiles", ids
/// separated by commas); all of them, in the built-in order, until edited
pub fn qs_order(st: &State) -> Vec<String> {
    let all: Vec<&str> = st.toggles.iter().map(|t| t.id).collect();
    match st.store.data.prefs.get("qs_tiles") {
        Some(v) => v.split(',').filter(|x| all.contains(x)).map(String::from).collect(),
        None => all.iter().map(|x| x.to_string()).collect(),
    }
}

fn set_qs_order(st: &mut State, v: &[String]) {
    st.store.data.prefs.insert("qs_tiles".into(), v.join(","));
    st.store.save();
}

pub fn push_toggles(ui: &AppWindow, st: &State) {
    let sysg = ui.global::<Sys>();
    let shg = ui.global::<Shell>();
    let item = |t: &Toggle| {
        // Night Light follows its Settings switch
        let pref = |k: &str| st.store.data.prefs.get(k).map(|v| v == "1").unwrap_or(false);
        let on = match t.id {
            "wifi" | "bt" | "dati" => st.toggle_on(t.id),
            "night" => pref("nightlight"),
            "rot" => sysg.get_auto_rotate(),
            "abright" => pref("autobright"),
            "alarm" => !ui.global::<Clock>().get_next_alarm().is_empty(),
            "detox" => ui.global::<crate::DetoxG>().get_active(),
            "rec" => crate::ctl_rec::is_recording(),
            "caffeine" => sysg.get_caffeine(),
            "gray" => sysg.get_reading_mode(),
            "tlock" => shg.get_touch_locked(),
            "perf" => sysg.get_perf_profile() != 1,
            "sleeptimer" => sysg.get_sleep_timer_min() > 0,
            "mini" => shg.get_mini_mode() > 0,
            "adblock" => sysg.get_adblock_on(),
            _ => t.on,
        };
        let label: String = match t.id {
            "perf" => match sysg.get_perf_profile() {
                0 => crate::i18n::tr("Cool"),
                2 => crate::i18n::tr("60 FPS"),
                _ => crate::i18n::tr("Balanced"),
            },
            "sleeptimer" => {
                let m = sysg.get_sleep_timer_min();
                if m > 0 { format!("Sleep {m}m") } else { crate::i18n::tr("Sleep timer") }
            }
            _ => crate::i18n::tr(t.label),
        };
        ToggleItem { id: t.id.into(), label: label.into(), glyph: glyph(ui, t.id), on }
    };
    let hide_android = st.live && !sys::waydroid_installed();
    let order = qs_order(st);
    let v: Vec<ToggleItem> = order.iter().filter(|id| !(hide_android && id.as_str() == "android")).filter_map(|id| st.toggles.iter().find(|t| t.id == id)).map(item).collect();
    let hidden: Vec<ToggleItem> = st.toggles.iter().filter(|t| !(hide_android && t.id == "android") && !order.iter().any(|o| o == t.id)).map(item).collect();
    let s = ui.global::<Sys>();
    s.set_toggles(model(v));
    s.set_toggles_hidden(model(hidden));
    s.set_wifi_on(st.toggle_on("wifi"));
    if st.toggle_on("airplane") {
        s.set_wifi_connected(false);
        s.set_bt_connected(false);
        s.set_has_cell(false);
        s.set_cell_bars(0);
        s.set_cell_tech("".into());
    }
    s.set_data_on(st.toggle_on("dati"));
    s.set_bt_on(st.toggle_on("bt"));
    s.set_dnd_on(st.toggle_on("dnd"));
    s.set_eco_on(st.toggle_on("eco"));
    s.set_saver_words(crate::system::saver_words().into());
    s.set_torch_on(st.toggle_on("torcia"));
}

fn badge_for(st: &State, id: &str) -> i32 {
    match id {
        "messages" => st.store.threads().iter().map(|t| t.2 as i32).sum(),
        "phone" => st.missed,
        _ => 0,
    }
}

/// The home's own icons for these app ids, in this order (the share menu)
pub fn entries_for(ui: &AppWindow, ids: &[String]) -> Vec<AppEntry> {
    let cat = catalog();
    let Some(st) = shared() else { return Vec::new() };
    let Ok(s) = st.try_borrow() else { return Vec::new() };
    ids.iter()
        .filter_map(|i| cat.iter().find(|(c, ..)| c == i))
        .map(|(id, name, android, icon)| entry(ui, &s, id, name, *android, icon.clone()))
        .collect()
}

fn entry(ui: &AppWindow, st: &State, id: &str, name: &str, android: bool, icon: Option<PathBuf>) -> AppEntry {
    if id.starts_with("folder.") {
        let cat = catalog();
        let f = live_folders(st, &cat).into_iter().find(|f| f.id == id).unwrap_or_default();
        let kids: Vec<MiniIcon> = f
            .apps
            .iter()
            .take(4)
            .filter_map(|a| cat.iter().find(|(c, _, _, _)| c == a))
            .map(|(a, _, an, icon)| {
                let pic = icon.as_deref().and_then(|p| Image::load_from_path(p).ok());
                MiniIcon {
                    glyph: if *an { SharedString::new() } else { glyph(ui, a) },
                    has_picture: pic.is_some(),
                    picture: pic.unwrap_or_default(),
                    tone: crate::style::app_tone(a).0,
                    tone_on: crate::style::app_tone(a).1,
                }
            })
            .collect();
        return AppEntry {
            id: id.into(),
            name: name.into(),
            initial: initial(name),
            badge: f.apps.iter().map(|a| badge_for(st, a)).sum(),
            running: f.apps.iter().any(|a| st.recents.iter().any(|r| &r.id == a)),
            folder: true,
            kids: model(kids),
            ..Default::default()
        };
    }
    let picture = icon.as_deref().and_then(|p| Image::load_from_path(p).ok());
    // system apps in the current language (Android, Linux and web apps keep their own name)
    let shown = if SYSTEM_APPS.iter().any(|(a, _, _)| *a == id) { crate::i18n::tr(name) } else { name.to_string() };
    let name = shown.as_str();
    AppEntry {
        folder: false,
        kids: Default::default(),
        id: id.into(),
        name: name.into(),
        initial: initial(name),
        android,
        glyph: if android { SharedString::new() } else { glyph(ui, id) },
        has_picture: picture.is_some(),
        picture: picture.unwrap_or_default(),
        badge: badge_for(st, id),
        tone: crate::style::app_tone(id).0,
        tone_on: crate::style::app_tone(id).1,
        removable: android || id.starts_with("linux.") || id.starts_with("web:") || (SYSTEM_APPS.iter().any(|(a, _, _)| *a == id) && !FIXED_APPS.contains(&id)),
        running: st.recents.iter().any(|r| r.id == id),
    }
}

thread_local! {
    static DEMO_ANDROID: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// Aggiunge un'app Android finta (installatore APK nella demo)
pub fn add_demo_android(id: &str, name: &str) {
    DEMO_ANDROID.with(|d| {
        let mut d = d.borrow_mut();
        if !d.iter().any(|(i, _)| i == id) {
            d.push((id.to_string(), name.to_string()));
        }
    });
}

/// App Android finte per demo e screenshot
pub fn set_demo_android(v: Vec<(String, String)>) {
    DEMO_ANDROID.with(|d| *d.borrow_mut() = v);
}

/// Tutte le app: (id, nome, android, icona)
pub fn catalog() -> Vec<(String, String, bool, Option<PathBuf>)> {
    let mut v: Vec<_> = SYSTEM_APPS
        .iter()
        .filter(|(id, _, _)| !removed(id))
        .map(|(id, n, _)| (id.to_string(), n.to_string(), false, None))
        .collect();
    DEMO_ANDROID.with(|d| {
        for (id, n) in d.borrow().iter() {
            v.push((id.clone(), n.clone(), true, None));
        }
    });
    for (pkg, name, icon) in sys::android_apps() {
        v.push((pkg, name, true, icon));
    }
    for (id, name, icon) in crate::linux_apps::installed_apps() {
        v.push((id, name, false, icon));
    }
    // websites added to the home from the browser
    for (id, name, _, icon) in crate::ctl_browser::shortcuts() {
        v.push((id, name, false, icon));
    }
    v
}

/// App della griglia nell'ordine scelto dall'utente (le nuove in coda), senza quelle del dock
/// Folders that still hold two apps or more (fewer: the app goes back on the home)
fn live_folders(st: &State, cat: &[(String, String, bool, Option<PathBuf>)]) -> Vec<crate::store::Folder> {
    st.store
        .data
        .folders
        .iter()
        .map(|f| {
            let mut f = f.clone();
            f.apps.retain(|a| cat.iter().any(|(c, _, _, _)| c == a) && !st.store.data.dock.contains(a));
            f
        })
        .filter(|f| f.apps.len() >= 2)
        .collect()
}

/// A name for a new folder from what is in it
fn folder_name(a: &str, b: &str) -> String {
    let game = |x: &str| matches!(x, "2048" | "tower") || x.starts_with("linux.gnome-chess") || x.starts_with("linux.gnome-mines") || x.starts_with("linux.gnome-sudoku");
    let media = |x: &str| matches!(x, "music" | "radio" | "camera" | "files");
    let tools = |x: &str| matches!(x, "calculator" | "clock" | "calendar" | "notes" | "weather" | "settings" | "store");
    let android = |x: &str| x.contains('.') && !x.starts_with("linux.") && !x.starts_with("folder.");
    if game(a) && game(b) {
        "Games".into()
    } else if media(a) && media(b) {
        "Media".into()
    } else if tools(a) && tools(b) {
        "Tools".into()
    } else if a.starts_with("linux.") && b.starts_with("linux.") {
        "Linux".into()
    } else if android(a) && android(b) {
        "Android".into()
    } else {
        "Folder".into()
    }
}

/// True when the Guest / Kids profile is on and this app is hidden in it
pub fn guest_hidden(st: &State, id: &str) -> bool {
    if st.store.data.prefs.get("guest_on").map(|v| v != "1").unwrap_or(true) {
        return false;
    }
    st.store.data.prefs.get("guest_hide").map(|v| v.split(',').any(|x| x == id)).unwrap_or(false)
}

pub fn grid_apps(st: &State) -> Vec<(String, String, bool, Option<PathBuf>)> {
    let cat = catalog();
    let folders = live_folders(st, &cat);
    let mut all: Vec<_> = cat
        .into_iter()
        .filter(|(id, _, _, _)| !st.store.data.dock.contains(id) && !folders.iter().any(|f| f.apps.contains(id)) && !guest_hidden(st, id))
        .collect();
    for f in &folders {
        all.push((f.id.clone(), f.name.clone(), false, None));
    }
    let order = &st.store.data.app_order;
    all.sort_by_key(|(id, _, _, _)| order.iter().position(|o| o == id).unwrap_or(usize::MAX));
    all
}

pub fn push_apps(ui: &AppWindow, st: &State) {
    let q = st.search.to_lowercase();
    let grid: Vec<AppEntry> = if q.is_empty() {
        grid_apps(st).into_iter().map(|(id, n, a, icon)| entry(ui, st, &id, &n, a, icon)).collect()
    } else {
        catalog().into_iter().filter(|(id, n, _, _)| n.to_lowercase().contains(&q) && !guest_hidden(st, id)).map(|(id, n, a, icon)| entry(ui, st, &id, &n, a, icon)).collect()
    };
    let cat = catalog();
    let dock = st
        .store
        .data
        .dock
        .iter()
        .filter_map(|id| cat.iter().find(|(c, _, _, _)| c == id && !guest_hidden(st, c)))
        .map(|(id, n, a, icon)| entry(ui, st, id, n, *a, icon.clone()))
        .collect::<Vec<_>>();
    let g = ui.global::<Shell>();
    g.set_dock_full(dock.len() >= crate::store::DOCK_MAX);
    g.set_apps(model(grid));
    g.set_dock(model(dock));
}

fn remove_demo_android(id: &str) {
    DEMO_ANDROID.with(|d| d.borrow_mut().retain(|(x, _)| x != id));
}

thread_local! {
    /// Last picture of each recent app, for the switcher
    static SHOTS: RefCell<std::collections::HashMap<String, slint::Image>> = RefCell::new(Default::default());
}

/// Picture of the app on screen, a third of the size (240 x 427): one
/// offscreen render and a read back, taken while the app is still full screen
fn capture_app(ui: &AppWindow) {
    // Skip synchronous GPU glReadPixels snapshot when Remove Animations or Lite mode is on
    // (avoids 60-90 ms UI frame stalls on Adreno 504 under sysmem rendering).
    if ui.global::<Theme>().get_no_anim() || ui.global::<Theme>().get_lite() {
        return;
    }
    let g = ui.global::<Shell>();
    if !g.get_app_open() {
        return;
    }
    let id = g.get_app_id().to_string();
    ui.global::<Shell>().set_capturing(true);
    let buf = ui.window().take_snapshot();
    ui.global::<Shell>().set_capturing(false);
    let buf = match buf {
        Ok(b) => b,
        Err(e) => {
            // logged once: the recent card shows the icon
            thread_local! { static TOLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
            if !TOLD.with(|t| t.replace(true)) {
                eprintln!("recents: no app picture ({e})");
            }
            return;
        }
    };
    let (w, h) = (buf.width() as usize, buf.height() as usize);
    if w < 3 || h < 3 {
        return;
    }
    let (tw, th) = (w / 3, h / 3);
    let src = buf.as_slice();
    let mut out = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(tw as u32, th as u32);
    let dst = out.make_mut_slice();
    // Fast 1-tap subsampling (4x faster on Cortex-A53 than 2x2 average per pixel)
    for y in 0..th {
        let row = (y * 3) * w;
        let dst_row = y * tw;
        for x in 0..tw {
            let p = src[row + x * 3];
            dst[dst_row + x] = slint::Rgba8Pixel { r: p.r, g: p.g, b: p.b, a: 255 };
        }
    }
    // a black read back (the GPU gave nothing, or an outside app drawn by
    // the compositor): no picture, the card shows the app's icon instead
    let lit = out.as_slice().iter().step_by(7).filter(|p| p.r as u16 + p.g as u16 + p.b as u16 > 30).count();
    // the last picture, for diagnosis over the cable (small PPM in /tmp),
    // written on its own thread: a file write here stalled the start of
    // the closing gesture
    {
        let rgb: Vec<u8> = out.as_slice().iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        crate::bg(move || {
            let mut f = format!("P6\n{tw} {th}\n255\n").into_bytes();
            f.extend_from_slice(&rgb);
            let _ = std::fs::write("/tmp/cheip-shot.ppm", f);
        });
        thread_local! { static SHOT_LOGS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
        if SHOT_LOGS.with(|c| { let n = c.get(); c.set(n + 1); n < 5 }) {
            eprintln!("recents: picture of {id} {w}x{h}, lit {}%", lit * 7 * 100 / (tw * th).max(1));
        }
    }
    if lit * 7 < tw * th / 50 {
        SHOTS.with(|m| m.borrow_mut().remove(&id));
        g.set_has_app_shot(false);
        return;
    }
    let img = slint::Image::from_rgba8(out);
    g.set_app_shot(img.clone());
    g.set_has_app_shot(true);
    SHOTS.with(|m| m.borrow_mut().insert(id, img));
}

pub fn push_recents(ui: &AppWindow, st: &State) {
    let v = st
        .recents
        .iter()
        .enumerate()
        .map(|(i, r)| RecentItem {
            id: r.id.clone().into(),
            name: r.name.clone().into(),
            glyph: glyph(ui, &r.id),
            mem: crate::ctl_mem::app_mem(&r.id, r.android, st.live),
            state: (if i == 0 { "last opened" } else if r.android { "Android, paused" } else { "paused" }).into(),
            android: r.android,
            shot: SHOTS.with(|m| m.borrow().get(&r.id).cloned()).unwrap_or_default(),
            has_shot: SHOTS.with(|m| m.borrow().contains_key(&r.id)),
        })
        .collect();
    ui.global::<Shell>().set_recents(model(v));
}

thread_local! {
    /// Highest notification id seen so far (i32::MIN = nothing pushed yet)
    static NOTIF_MAX: std::cell::Cell<i32> = const { std::cell::Cell::new(i32::MIN) };
}

pub fn push_notifs(ui: &AppWindow, st: &State) {
    let s = ui.global::<Sys>();
    s.set_notifications(model(st.notifs.clone()));
    // Edge lighting: a brief glow when a brand new notification arrives
    {
        let max_id = st.notifs.iter().map(|n| n.id).max().unwrap_or(-1);
        let fresh = NOTIF_MAX.with(|m| {
            let prev = m.get();
            if prev == i32::MIN {
                m.set(max_id);
                false
            } else if max_id > prev {
                m.set(max_id);
                true
            } else {
                false
            }
        });
        if fresh {
            let theme = ui.global::<Theme>();
            if s.get_edge_light_on() && !theme.get_lite() && !theme.get_no_anim() {
                s.set_edge_pulse(s.get_edge_pulse() + 1);
            }
        }
    }
    // one icon per app, newest first; work in progress (downloads) left out
    let mut apps: Vec<(String, SharedString)> = Vec::new();
    let mut latest: Vec<NotifItem> = Vec::new();
    let detox = crate::ctl_detox::active(ui);
    for n in &st.notifs {
        if n.progress >= 0.0 || apps.iter().any(|(a, _)| a == n.app_id.as_str()) {
            continue;
        }
        // Detox: only the apps that may still reach you show an icon
        if detox && !crate::ctl_detox::allowed(n.app_id.as_str()) {
            continue;
        }
        apps.push((n.app_id.to_string(), n.glyph.clone()));
        latest.push(n.clone());
    }
    s.set_notif_latest(model(latest));
    s.set_notif_apps(model(apps.iter().map(|(a, _)| SharedString::from(a.as_str())).collect()));
    s.set_notif_icons(model(apps.into_iter().map(|(_, g)| g).collect()));
}

fn push_calendar(ui: &AppWindow, st: &State) {
    let (y, m) = (st.cal_year, st.cal_month);
    let first = cal::first_column(y, m);
    let days = cal::days_in_month(y, m);
    let sel = st.cal_sel.min(days);
    let cells = (1..=days)
        .map(|d| {
            let slot = first + d - 1;
            DayCell {
                n: d as i32,
                col: (slot % 7) as i32,
                row: (slot / 7) as i32,
                in_month: true,
                today: NaiveDate::from_ymd_opt(y, m, d) == Some(st.today),
                selected: d == sel,
                has_events: st.store.has_events(&cal::iso(y, m, d)),
            }
        })
        .collect();
    let c = ui.global::<Cal>();
    // "November" this year, "Jan 2027" another year (always fits)
    // the month as a heading: capital first letter in every language
    let mname: String = { let n = crate::i18n::tr(cal::MONTHS[(m - 1) as usize]); let mut c = n.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default() };
    let label = if y == st.today.year() { mname } else { format!("{} {}", mname.chars().take(3).collect::<String>(), y) };
    c.set_month_label(label.into());
    c.set_cells(model(cells));
    if let Some(date) = NaiveDate::from_ymd_opt(y, m, sel) {
        c.set_selected_label(cal::long_label(date).into());
    }
    let item = |e: crate::store::Event, with_day: bool| {
        let d = NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok();
        let start = d.and_then(|d| d.and_hms_opt(0, 0, 0)).map(|t| t + chrono::Duration::minutes(time_minutes(&e.time)));
        let tm = time_minutes(&e.time);
        EventItem {
            id: e.id as i32,
            h: (tm / 60) as i32,
            m: (tm % 60) as i32,
            time: e.time.into(),
            title: e.title.into(),
            remind: REMIND_MINUTES.iter().position(|m| *m == e.remind).unwrap_or(0) as i32,
            remind_label: remind_label(e.remind).into(),
            day: if with_day {
                d.map(|d| if d == st.today { "Today".to_string() } else if d == st.today.succ_opt().unwrap_or(d) { "Tomorrow".to_string() } else { cal::short_label(d) }).unwrap_or_default()
            } else {
                String::new()
            }
            .into(),
            past: start.map(|t| t < Local::now().naive_local()).unwrap_or(false),
        }
    };
    let events = st.store.events_on(&cal::iso(y, m, sel)).into_iter().map(|e| item(e, false)).collect();
    c.set_events(model(events));
    let upcoming = st.store.upcoming(&st.today.format("%Y-%m-%d").to_string(), 4).into_iter().map(|e| item(e, true)).collect();
    c.set_upcoming(model(upcoming));
    c.set_on_today(y == st.today.year() && m == st.today.month() && sel == st.today.day());
    let def = st.store.data.prefs.get("cal_remind").and_then(|v| v.parse().ok()).unwrap_or(1);
    c.set_default_remind(def);
}

/// Reminder choices, in minutes (0: none)
pub const REMIND_MINUTES: [i32; 4] = [0, 30, 60, 120];

fn remind_label(m: i32) -> String {
    match m {
        0 => "No reminder".into(),
        m if m < 60 => format!("{m} min before"),
        60 => "1 hour before".into(),
        m => format!("{} hours before", m / 60),
    }
}

fn time_minutes(t: &str) -> i64 {
    let (h, m) = t.split_once(':').unwrap_or(("0", "0"));
    h.parse::<i64>().unwrap_or(0) * 60 + m.parse::<i64>().unwrap_or(0)
}

/// The next calendar reminder still to be shown (Unix seconds)
pub fn next_reminder(events: &[crate::store::Event]) -> Option<i64> {
    let now = Local::now().naive_local();
    events
        .iter()
        .filter(|e| e.remind > 0 && !e.reminded)
        .filter_map(|e| {
            let day = NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok()?;
            let start = day.and_hms_opt(0, 0, 0)? + chrono::Duration::minutes(time_minutes(&e.time));
            // started already: calendar_reminders drops it without ringing
            (now < start + chrono::Duration::minutes(1)).then(|| start - chrono::Duration::minutes(e.remind as i64))
        })
        .filter_map(crate::ctl_clock::unix_secs)
        .min()
}

/// Every minute: events whose reminder time came (and not started yet more
/// than a minute ago) ring once, like Google Calendar
fn calendar_reminders(ui: &AppWindow) {
    let Some(st) = shared() else { return };
    let Ok(mut s) = st.try_borrow_mut() else { return };
    let now = Local::now().naive_local();
    let mut due = Vec::new();
    for e in s.store.data.events.iter_mut() {
        if e.remind <= 0 || e.reminded {
            continue;
        }
        let Some(start) = NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)).map(|t| t + chrono::Duration::minutes(time_minutes(&e.time))) else { continue };
        let at = start - chrono::Duration::minutes(e.remind as i64);
        if now >= at && now < start + chrono::Duration::minutes(1) {
            e.reminded = true;
            let left = (start - now).num_minutes().max(0);
            let when = if left == 0 { "Now".to_string() } else if left < 60 { format!("In {left} min") } else if left % 60 == 0 { format!("In {} h", left / 60) } else { format!("In {} h {} min", left / 60, left % 60) };
            due.push((e.title.clone(), format!("{when}, at {}", e.time)));
        } else if now >= start + chrono::Duration::minutes(1) && now < start + chrono::Duration::hours(24) {
            // the phone was off at reminder time: never ring late
            e.reminded = true;
        }
    }
    if due.is_empty() {
        return;
    }
    s.store.save();
    for (title, text) in due {
        post(ui, &mut s, "calendar", &title, &text, crate::feedback::Sound::Notification);
    }
}

/// The Notes app's "Sort notes by" changed: the list again, in the new order
pub fn notes_resort(ui: &AppWindow) {
    if let Some(st) = shared() {
        if let Ok(s) = st.try_borrow() {
            push_notes(ui, &s);
        }
    }
}

fn push_notes(ui: &AppWindow, st: &State) {
    let mut list = st.store.sorted_notes(st.note_filter == 1);
    // by title when chosen in the app's settings; pinned notes stay first
    if st.store.data.prefs.get("notes_sort").map(|v| v == "1").unwrap_or(false) {
        list.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())));
    }
    let rows = list.len().div_ceil(2) as i32;
    let v = list
        .into_iter()
        .enumerate()
        .map(|(i, n)| {
            // checklist preview: open items first, then the done ones
            let mut rows: Vec<CheckRow> = note_rows(&n, false);
            rows.extend(note_rows(&n, true));
            let more = rows.len().saturating_sub(3) as i32;
            rows.truncate(3);
            // the body stands in for the items on the home widget
            let body = if n.checklist { n.items.iter().filter(|c| !c.done).map(|c| c.text.as_str()).collect::<Vec<_>>().join(", ") } else { n.body.clone() };
            NoteItem {
                id: n.id,
                title: n.title.into(),
                body: body.into(),
                pinned: n.pinned,
                col: (i % 2) as i32,
                row: (i / 2) as i32,
                checklist: n.checklist,
                preview: model(rows),
                more,
            }
        })
        .collect();
    let g = ui.global::<Notes>();
    g.set_notes(model(v));
    g.set_rows(rows);
    g.set_filter(st.note_filter);
}

/// The items of a checklist, to do (done = false) or done, in their order
fn note_rows(n: &crate::store::Note, done: bool) -> Vec<CheckRow> {
    n.items
        .iter()
        .enumerate()
        .filter(|(_, c)| c.done == done)
        .map(|(i, c)| CheckRow { idx: i as i32, text: c.text.clone().into(), done: c.done })
        .collect()
}

/// The note open in the editor, for the checklist view
fn push_open_note(ui: &AppWindow, st: &State, id: i32) {
    let g = ui.global::<Notes>();
    match st.store.note(id) {
        Some(n) => {
            g.set_cur_checklist(n.checklist);
            g.set_cur_title(n.title.clone().into());
            g.set_cur_todo(model(note_rows(n, false)));
            g.set_cur_done(model(note_rows(n, true)));
        }
        None => {
            g.set_cur_checklist(false);
            g.set_cur_title("".into());
            g.set_cur_todo(model(vec![]));
            g.set_cur_done(model(vec![]));
        }
    }
}

/// Home widgets in order. Before 0.6.0 there were three switches (memory,
/// battery, storage): the ones that were on become the first list
pub const WIDGET_KINDS: [&str; 8] = ["ram", "bat", "disk", "weather", "music", "calendar", "alarm", "notes"];

pub fn widgets_of(st: &State) -> Vec<String> {
    if let Some(v) = st.store.data.prefs.get("widgets") {
        return v.split(',').filter(|k| WIDGET_KINDS.contains(k)).map(String::from).take(4).collect();
    }
    let on = |k: &str, def: bool| st.store.data.prefs.get(&format!("p_w_{k}")).map(|v| v != "0").unwrap_or(def);
    let mut v: Vec<String> = Vec::new();
    for (k, def) in [("ram", true), ("bat", true), ("disk", false)] {
        if on(k, def) {
            v.push(k.to_string());
        }
    }
    if on("weather", false) {
        v.insert(0, "weather".into());
    }
    v.truncate(4);
    v
}

pub fn push_widgets(ui: &AppWindow, st: &State) {
    let v: Vec<SharedString> = widgets_of(st).into_iter().map(Into::into).collect();
    ui.global::<Shell>().set_widgets(model(v));
}

fn save_widgets(st: &mut State, v: &[String]) {
    st.store.data.prefs.insert("widgets".into(), v.join(","));
    st.store.save();
}

/// Night Light now: on by hand or on its schedule, with its strength
pub fn update_night(ui: &AppWindow) {
    let Some(st) = shared() else { return };
    let Ok(st) = st.try_borrow() else { return };
    let p = &st.store.data.prefs;
    let manual = p.get("nightlight").map(|v| v == "1").unwrap_or(false);
    let sched = p.get("nightsched").cloned().unwrap_or_else(|| "Off".into());
    let level: f32 = p.get("nightlevel").and_then(|v| v.parse().ok()).unwrap_or(0.5);
    let now = Local::now();
    let mins = now.hour() as i32 * 60 + now.minute() as i32;
    let sun = crate::ctl_weather::current_latlon()
        .and_then(|(la, lo)| crate::night::sun_times(la, lo, now.ordinal(), now.offset().local_minus_utc() / 60));
    let on = crate::night::active(manual, &sched, mins, sun);
    let bedtime_min = if BEDTIME_ACTIVE.with(|b| b.get()) { 0.09 } else { 0.0 };
    // Night reading: full-screen grayscale + a strong blue-light cut
    let reading = p.get("night_reading").map(|v| v == "1").unwrap_or(false);
    if reading {
        ui.global::<Sys>().set_reading_mode(true);
    }
    // a light warm veil: 0.08..0.35 was far too yellow even at the minimum
    let alpha = if reading {
        (0.55 + 0.3 * level.clamp(0.0, 1.0)).max(bedtime_min)
    } else if on {
        (0.025 + 0.125 * level.clamp(0.0, 1.0)).max(bedtime_min)
    } else {
        bedtime_min
    };
    ui.global::<Sys>().set_night_alpha(alpha);
}

pub fn push_all(ui: &AppWindow, st: &State) {
    push_widgets(ui, st);
    push_toggles(ui, st);
    push_apps(ui, st);
    push_recents(ui, st);
    push_calendar(ui, st);
    push_notes(ui, st);
    push_notifs(ui, st);
    crate::ctl_comm::push(ui, st);
    crate::ctl_web::push(ui, st);
    crate::ctl_files::push(ui, st);
}

// ---------- OTA ----------

/// Store: "Check for updates" also asks for a new Cheip OS
pub fn check_os_update(ui: &AppWindow) {
    let live = shared().map(|s| s.borrow().live).unwrap_or(false);
    check_update(ui, live);
}

fn check_update(ui: &AppWindow, live: bool) {
    let s = ui.global::<Sys>();
    if !live {
        s.set_update_available(false);
        s.set_update_state("You're up to date".into());
        return;
    }
    s.set_update_state("Checking…".into());
    let weak = ui.as_weak();
    if update::is_gtolte_device() {
        std::thread::spawn(move || {
            let res = update::fetch_gtolte();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = weak.upgrade() else { return };
                let s = ui.global::<Sys>();
                match res {
                    Ok(up) if up.available => {
                        s.set_update_available(true);
                        s.set_update_version(up.tag.into());
                        s.set_update_state(up.notes.into());
                    }
                    Ok(up) => {
                        s.set_update_available(false);
                        s.set_update_state(format!("Up to date · {}", up.notes).into());
                    }
                    Err(_) => s.set_update_state("GitHub unreachable".into()),
                }
            });
        });
        return;
    }
    std::thread::spawn(move || {
        let res = update::fetch(&update::manifest_url());
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            let s = ui.global::<Sys>();
            match res {
                Ok(m) if update::is_newer(&m.version, VERSION) && update::supports_device(&m) && m.kind == "apps" => {
                    // an update of single apps: each one is announced and
                    // shown in the Store with its own Update button
                    crate::appinfo::set_remote(&m.apps);
                    APPS_RELEASE.store(true, std::sync::atomic::Ordering::Relaxed);
                    #[cfg(feature = "native")]
                    crate::ctl_store::push(&ui);
                    s.set_update_available(false);
                    s.set_update_state("You're up to date".into());
                    if let Some(st) = shared() {
                        let mut st = st.borrow_mut();
                        // said once for each release
                        if st.store.data.prefs.get("apps_told").map(|v| v.as_str()) != Some(m.version.as_str()) {
                            st.store.data.prefs.insert("apps_told".into(), m.version.clone());
                            st.store.save();
                            let ups: Vec<(String, String)> = SYSTEM_APPS.iter().filter(|a| !removed(a.0)).filter_map(|a| crate::appinfo::update(a.0).map(|i| (a.1.to_string(), i.version))).collect();
                            match ups.len() {
                                0 => {}
                                1 => { post(&ui, &mut st, "store", &format!("{} {}", ups[0].0, ups[0].1), "Update ready. Open the Store to install it", crate::feedback::Sound::Notification); }
                                n => {
                                    let names: Vec<&str> = ups.iter().map(|u| u.0.as_str()).take(4).collect();
                                    post(&ui, &mut st, "store", &format!("{n} app updates"), &names.join(", "), crate::feedback::Sound::Notification);
                                }
                            }
                        }
                    }
                }
                Ok(m) if update::is_newer(&m.version, VERSION) && update::supports_device(&m) => {
                    APPS_RELEASE.store(false, std::sync::atomic::Ordering::Relaxed);
                    crate::appinfo::set_remote(&m.apps);
                    #[cfg(feature = "native")]
                    crate::ctl_store::push(&ui);
                    if !s.get_update_available() {
                        if let Some(st) = shared() {
                            let mut st = st.borrow_mut();
                            st.notify("settings", "System update", &format!("Cheip OS {} is ready to install", m.version));
                            push_notifs(&ui, &st);
                        }
                    }
                    s.set_update_available(true);
                    s.set_update_version(m.version.clone().into());
                    let note = if m.notes.is_empty() { "Ready to install".to_string() } else { m.notes.clone() };
                    s.set_update_state(note.into());
                }
                Ok(_) => {
                    crate::appinfo::clear_remote();
                    s.set_update_available(false);
                    s.set_update_state("You're up to date".into());
                }
                Err(_) => s.set_update_state("Server unreachable".into()),
            }
        });
    });
}

/// The update that is waiting only brings new versions of apps
pub static APPS_RELEASE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Developer options: Show taps & pointer location (read by the touch hook)
pub static SHOW_TAPS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn apps_release() -> bool {
    APPS_RELEASE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Install the waiting Cheip OS update (the Store's Update on a Cheip app)
pub fn start_os_update(ui: &AppWindow) {
    let live = shared().map(|s| s.borrow().live).unwrap_or(false);
    install_update(ui, live);
}

fn install_update(ui: &AppWindow, live: bool) {
    let s = ui.global::<Sys>();
    if !live {
        s.set_update_available(false);
        s.set_update_ready(true);
        s.set_update_state("Installed, restart to finish".into());
        return;
    }
    s.set_update_state("Downloading…".into());
    s.set_update_progress(0.0);
    let weak = ui.as_weak();
    let gtolte = update::is_gtolte_device();
    std::thread::spawn(move || {
        let _ = std::fs::remove_file("/run/cheip-update-progress");
        let cmd = if gtolte { "update-gtolte" } else { "update" };
        let child = std::process::Command::new("doas").args(["/usr/libexec/cheip/cheip-helper", cmd]).spawn();
        let ok = match child {
            Ok(mut c) => loop {
                // apk progress: the last "done/total" line
                let p = std::fs::read_to_string("/run/cheip-update-progress").ok().and_then(|t| {
                    let l = t.lines().last()?.to_string();
                    let (a, b) = l.split_once('/')?;
                    // apk 3 writes "done/total download": the total is the first word
                    let b = b.split_whitespace().next()?;
                    let (a, b) = (a.trim().parse::<f64>().ok()?, b.parse::<f64>().ok()?);
                    (b > 0.0).then(|| (a / b).clamp(0.0, 1.0) as f32)
                });
                if let Some(p) = p {
                    let w = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            let s = ui.global::<Sys>();
                            s.set_update_progress(p);
                            s.set_update_state(format!("Installing… {}%", (p * 100.0).round() as i32).into());
                            #[cfg(feature = "native")]
                            crate::ctl_store::push(&ui);
                        }
                    });
                }
                match c.try_wait() {
                    Ok(Some(st)) => break st.success(),
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(300)),
                    Err(_) => break false,
                }
            },
            Err(_) => false,
        };
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            let s = ui.global::<Sys>();
            s.set_update_progress(-1.0);
            if ok {
                crate::appinfo::clear_remote();
            }
            #[cfg(feature = "native")]
            crate::ctl_store::push(&ui);
            if ok && apps_release() {
                // apps only: the new ones are in the interface, which starts
                // again by itself (its service brings it back in two seconds)
                s.set_update_available(false);
                s.set_update_state("You're up to date".into());
                toast(&ui, "Apps updated. The screen comes back in a moment");
                slint::Timer::single_shot(std::time::Duration::from_millis(2200), || {
                    if let Some(st) = shared() {
                        if let Ok(st) = st.try_borrow() {
                            st.store.save_sync();
                        }
                    }
                    planned_restart();
                });
            } else if ok && gtolte {
                let need_reboot = std::path::Path::new("/run/cheip-need-reboot").exists();
                s.set_update_available(false);
                s.set_update_ready(true);
                s.set_update_state(if need_reboot { "Kernel + OS updated! Rebooting in 3s…" } else { "Updated! Restarting in 3s…" }.into());
                toast(&ui, if need_reboot { "Kernel + OS updated. Rebooting…" } else { "Updated! Restarting Cheip OS…" });
                slint::Timer::single_shot(std::time::Duration::from_millis(3000), move || {
                    if let Some(st) = shared() {
                        if let Ok(st) = st.try_borrow() {
                            st.store.save_sync();
                        }
                    }
                    if need_reboot {
                        let _ = crate::system::helper(&["power", "reboot"]);
                    } else {
                        planned_restart();
                    }
                });
            } else if ok {
                s.set_update_available(false);
                s.set_update_ready(true);
                s.set_update_dialog(true);
                s.set_update_state("Installed, restart to finish".into());
            } else {
                s.set_update_state("Install failed, try again".into());
            }
        });
    });
}

// ---------- collegamento ----------

/// `live = false` per screenshot e test: niente timer, niente comandi di sistema.
fn set_pref_ui(ui: &AppWindow, k: &str, v: i32) {
    let s = ui.global::<Sys>();
    match k {
        "notif_tone" => s.set_notif_tone(v),
        "snd_charge" => s.set_snd_charge(v != 0),
        "snd_lowbat" => s.set_snd_lowbat(v != 0),
        "snd_lock" => s.set_snd_lock(v != 0),
        "kbd_vibrate" => s.set_kbd_vibrate(v != 0),
        "touchvib" => s.set_touch_vib(v != 0),
        "vibrate_ring" => s.set_vibrate_on_ring(v != 0),
        "kbd_preview" => ui.global::<Kbd>().set_preview(v != 0),
        "boost" => s.set_boost(v != 0),
        "saver_auto" => s.set_saver_auto(v),
        "standby_clean" => s.set_standby_clean(v != 0),
        "low_warn" => s.set_low_warn(v),
        "nav_buttons" => s.set_nav_buttons(v != 0),
        "w_show" => s.set_w_show(v != 0),
        // the widgets' look, saved as whole percents
        "hero_alpha" => s.set_hero_alpha(v.clamp(0, 100) as f32 / 100.0),
        "hero_size" => s.set_hero_size(v.clamp(0, 2)),
        "hero_tone" => s.set_hero_tone(v.clamp(0, 3)),
        // the small widgets: colour, text size and what each one shows
        "w_tone" => s.set_w_tone(v.clamp(0, 3)),
        "w_text" => s.set_w_text(v.clamp(0, 2)),
        "w_sub_weather" => s.set_w_sub_weather(v != 0),
        "w_sub_music" => s.set_w_sub_music(v != 0),
        "w_sub_calendar" => s.set_w_sub_calendar(v != 0),
        "w_sub_ram" => s.set_w_sub_ram(v != 0),
        "w_bar_ram" => s.set_w_bar_ram(v != 0),
        "w_bar_bat" => s.set_w_bar_bat(v != 0),
        "w_bar_disk" => s.set_w_bar_disk(v != 0),
        // the home page that holds the big clock and the small widgets
        "w_page" => s.set_w_page(v.clamp(0, 9)),
        "w_alpha" => s.set_w_alpha(v.clamp(0, 100) as f32 / 100.0),
        "w_ram" => s.set_w_ram(v != 0),
        "w_bat" => s.set_w_bat(v != 0),
        "w_disk" => s.set_w_disk(v != 0),
        "aod_style" => s.set_aod_style(v.clamp(0, 3)),
        "aod_color" => s.set_aod_color(v.clamp(0, 4)),
        "aod_mode" => s.set_aod_mode(v.clamp(0, 2)),
        "smart_aod" => s.set_smart_aod(v != 0),
        "fps" => s.set_show_fps(v != 0),
        "w_weather" => {
            s.set_w_weather(v != 0);
            WEATHER_ON.store(v != 0, std::sync::atomic::Ordering::Relaxed);
        }
        _ => {}
    }
}

/// Lite rendering: forced on with software rendering, or chosen in Accessibility
pub fn set_lite_pref(ui: &AppWindow, on: bool) {
    let software = std::env::var("SLINT_BACKEND").map(|b| b.contains("software")).unwrap_or(false)
        || std::env::var("CHEIP_RENDERER").map(|r| r == "software").unwrap_or(false);
    ui.global::<Theme>().set_lite(on || software);
}

/// Remove animations (0ms everywhere): sets Theme.no-anim, lite mode and
/// keeps the animation scale preference in sync (0x when removed)
pub fn set_no_anim_pref(ui: &AppWindow, on: bool) {
    ui.global::<Theme>().set_no_anim(on);
    set_lite_pref(ui, on);
    if let Some(st) = shared() {
        if let Ok(mut s) = st.try_borrow_mut() {
            let cur = s.store.data.prefs.get("anim_scale").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
            if on && cur > 0.01 {
                s.store.data.prefs.insert("anim_scale_saved".into(), format!("{cur:.1}"));
                s.store.data.prefs.insert("anim_scale".into(), "0.0".into());
                ui.global::<Theme>().set_anim_scale(0.0);
                s.store.save();
            } else if !on && cur <= 0.01 {
                let prev = s.store.data.prefs.get("anim_scale_saved").and_then(|v| v.parse::<f32>().ok()).filter(|v| *v > 0.01).unwrap_or(1.0);
                s.store.data.prefs.insert("anim_scale".into(), format!("{prev:.1}"));
                ui.global::<Theme>().set_anim_scale(prev);
                s.store.save();
            }
        }
    }
}

/// Display size: small, default, large. A step of this screen's own scale
/// (2 on a 720 px wide phone, 3 on a 1080 px one: what the session set), so
/// the same choice looks the same on every device
pub fn apply_display_size(ui: &AppWindow, i: i32) {
    static BASE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    let base = *BASE.get_or_init(|| {
        std::env::var("CHEIP_SCALE_BASE").or_else(|_| std::env::var("SLINT_SCALE_FACTOR")).ok().and_then(|v| v.parse::<f32>().ok())
            .filter(|v| *v >= 0.5 && *v <= 8.0).unwrap_or_else(|| ui.window().scale_factor().max(0.5))
    });
    // large stops at 1.08: every screen was checked down to that width
    // a tablet: 600 px or more on the shorter side at the default size
    let px = ui.window().size();
    let tablet = px.width.min(px.height) as f32 / base >= 600.0;
    crate::system::TABLET.store(tablet, std::sync::atomic::Ordering::Relaxed);
    ui.global::<Sys>().set_tablet(tablet);
    let gtolte = crate::update::is_gtolte_device();
    ui.global::<Sys>().set_gtolte(gtolte);
    ui.global::<Sys>().set_android_legacy(gtolte);
    ui.global::<Sys>().set_dev(crate::system::dev_word().into());
    let scale = base * [0.875f32, 1.0, 1.08][i.clamp(0, 2) as usize];
    ui.global::<Sys>().set_display_size(i.clamp(0, 2));
    // On the phone's own screen the size is set when the interface starts
    // (main.rs reads the choice): changing it while running left the screen
    // laid out for the old size, in a corner or cut. On a PC window it can
    // change at once
    let live = shared().and_then(|s| s.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
    if !live {
        ui.window().dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: scale });
    }
}

/// Where the chosen display size waits for the next start of the interface
pub fn display_size_file() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".config/cheip/display-size")
}

/// Before the window exists: the scale of the screen times the chosen size
pub fn display_size_env() {
    let Some(base) = std::env::var("SLINT_SCALE_FACTOR").ok().and_then(|v| v.parse::<f32>().ok()).filter(|v| *v >= 0.5 && *v <= 8.0) else { return };
    let i = std::fs::read_to_string(display_size_file()).ok().and_then(|t| t.trim().parse::<usize>().ok()).unwrap_or(1).min(2);
    std::env::set_var("CHEIP_SCALE_BASE", base.to_string());
    if i != 1 {
        std::env::set_var("SLINT_SCALE_FACTOR", format!("{:.3}", base * [0.875f32, 1.0, 1.08][i]));
    }
}

/// A new display size picked in Settings: kept, and on the phone the
/// interface starts again with it (two seconds)
pub fn display_size_picked(ui: &AppWindow, i: i32) {
    let f = display_size_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&f, i.clamp(0, 2).to_string());
    let live = shared().and_then(|s| s.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
    if live {
        toast(ui, "The screen comes back in a moment with the new size");
        slint::Timer::single_shot(std::time::Duration::from_millis(1800), || {
            if let Some(st) = shared() {
                if let Ok(st) = st.try_borrow() {
                    st.store.save_sync();
                }
            }
            planned_restart();
        });
    }
}

/// The interface starts again on purpose (display size, apps update). The
/// session counts quick starts as crashes and after two drops to the CPU
/// renderer until a reboot: three size changes left the Lumia at 15 fps
/// (10/12). This mark tells it the start is not a crash
pub fn planned_restart() -> ! {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).filter(|d| d.is_dir()).unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    let _ = std::fs::write(run.join("gpu-ui-planned"), "1");
    std::process::exit(0);
}

/// Location mode chosen in Settings > Location: true = GPS only (no Wi-Fi lookup)
pub fn loc_device_only() -> bool {
    shared()
        .and_then(|st| st.try_borrow().ok().map(|s| s.store.data.prefs.get("loc_mode").map(|v| v == "device").unwrap_or(false)))
        .unwrap_or(false)
}

const TIMEOUTS: [u64; 6] = [15, 30, 60, 120, 300, 0];

/// Every second: turn the screen off after the chosen time without touches
fn screen_timeout_tick(ui: &AppWindow) {
    let Some(st) = shared() else { return };
    let sysg = ui.global::<Sys>();
    // Developer options: Stay awake while charging
    let stay_awake = st.borrow().store.data.prefs.get("stay_awake").map(|v| v == "1").unwrap_or(false);
    if stay_awake && (sysg.get_charging() || crate::system::charger_online().unwrap_or(false)) {
        return;
    }
    // Caffeine, Screen Recording, StandBy, or Screen Torch keeps screen awake
    if sysg.get_caffeine()
        || sysg.get_recording()
        || ui.global::<Cam>().get_recording()
        || ui.global::<Shell>().get_standby_active()
        || ui.global::<Shell>().get_screen_torch()
    {
        return;
    }
    let idx = sysg.get_screen_timeout().clamp(0, 5) as usize;
    let limit = TIMEOUTS[idx];
    if limit == 0 {
        return;
    }
    let now = crate::keys::mono_secs();
    let last = crate::keys::LAST_ACTIVITY.load(std::sync::atomic::Ordering::Relaxed);
    let busy = {
        let s = st.borrow();
        s.screen_off || s.ring_timer.is_some() || s.call.is_some()
    };
    // the screen stays on while an Android app opens (Android starting)
    #[cfg(feature = "native")]
    if !busy && crate::ctl_wl::android_pending() {
        return;
    }
    let timed_out = !busy && last > 0 && now.saturating_sub(last) >= limit;
    if timed_out && ui.global::<crate::GadgetsG>().get_pc_display_playing()
        && ui.global::<Shell>().get_app_open() && ui.global::<Shell>().get_app_id().as_str() == "gadgets" {
        return;
    }
    // Detox night clock: the screen stays on, dim, with only the clock
    if crate::ctl_detox::keep_awake(ui, timed_out) {
        return;
    }
    // StandBy Desk Clock / Photo Frame: auto-launch when charging in landscape (never over an open app)
    if timed_out && sysg.get_smart_aod() && sysg.get_standby_desk() && !ui.global::<Shell>().get_app_open() {
        let plugged = sysg.get_charging() || crate::system::charger_online().unwrap_or(false);
        let sz = ui.window().size();
        let land = ui.global::<Shell>().get_landscape() || sz.width > sz.height || crate::ctl_rotate::sensed_landscape();
        if plugged && land {
            enter_standby(ui, sysg.get_standby_photos());
            return;
        }
    }
    if timed_out {
        on_key(crate::keys::Key::Power);
    }
}

pub fn wire(ui: &AppWindow, store: Store, now: NaiveDateTime, live: bool) -> Shared {
    let st: Shared = Rc::new(RefCell::new(State::new(store, now, live)));
    UI.with(|u| *u.borrow_mut() = Some(ui.as_weak()));
    STATE.with(|s| *s.borrow_mut() = Some(st.clone()));
    {
        if live {
            let s = ui.global::<Sys>();
            s.set_has_backlight(sys::has_backlight());
            // the screen starts on: so do the lights of the hardware keys
            sys::set_key_lights(true);
            HAS_AUDIO.with(|a| a.set(sys::has_audio()));
            s.set_has_audio(sys::has_audio());
            // Design defaults (78%, Wi-Fi on) are for the demo: on the phone show nothing until read
            s.set_has_battery(false);
            s.set_has_wifi(false);
            s.set_has_cell(false);
        }
        // Simple int/bool settings saved by name
        let w = ui.as_weak();
        ui.global::<Sys>().on_pref(move |k, v| {
            let Some(ui) = w.upgrade() else { return };
            set_pref_ui(&ui, k.as_str(), v);
            if k.as_str() == "boost" {
                sys::helper(&["boost", if v != 0 { "on" } else { "off" }]);
            }
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                if k.as_str() == "detox_night" {
                    s.store.data.prefs.insert("detox_night".into(), v.to_string());
                } else {
                    s.store.data.prefs.insert(format!("p_{k}"), v.to_string());
                }
                s.store.save();
            }
        });
        let w = ui.as_weak();
        ui.global::<Sys>().on_set_weather_city(move |c| {
            let c = c.trim().to_string();
            if let Ok(mut g) = WEATHER_CITY.lock() {
                *g = c.clone();
            }
            if let Some(ui) = w.upgrade() {
                ui.global::<Sys>().set_weather_city(c.clone().into());
            }
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert("weather_city".into(), c);
                s.store.save();
            }
        });
        // First boot: welcome, then date and time on dials
        {
            let now = Local::now();
            let g = ui.global::<Setup>();
            g.set_year(now.year().clamp(2024, 2099));
            g.set_month(now.month() as i32);
            g.set_day(now.day() as i32);
            g.set_hour(now.hour() as i32);
            g.set_minute(now.minute() as i32);
            let (fd, nd) = month_shape(now.year(), now.month());
            g.set_first_dow(fd);
            g.set_days(nd);
            let done = shared().map(|st| st.borrow().store.data.prefs.contains_key("setup_done")).unwrap_or(true);
            g.set_show(live && !done);
            let w = ui.as_weak();
            g.on_month_changed(move |y, m| {
                let Some(ui) = w.upgrade() else { return };
                let g = ui.global::<Setup>();
                let (fd, nd) = month_shape(y, m as u32);
                g.set_first_dow(fd);
                g.set_days(nd);
                if g.get_day() > nd {
                    g.set_day(nd);
                }
            });
            let w = ui.as_weak();
            g.on_finish(move || {
                let Some(ui) = w.upgrade() else { return };
                let g = ui.global::<Setup>();
                ui.global::<Sys>().invoke_set_datetime(g.get_year(), g.get_month(), g.get_day(), g.get_hour(), g.get_minute());
                if g.get_editing() {
                    // from Settings: apply and close, no welcome animation
                    g.set_editing(false);
                    g.set_show(false);
                    return;
                }
                if let Some(st) = shared() {
                    let mut s = st.borrow_mut();
                    s.store.data.prefs.insert("setup_done".into(), "1".into());
                    s.store.save();
                }
                // Straight to the home, behind a short "getting ready" animation
                crate::keys::touch_activity();
                g.set_step(4);
                ui.global::<Shell>().set_screen(ScreenId::Home);
                let w = ui.as_weak();
                slint::Timer::single_shot(std::time::Duration::from_millis(1600), move || {
                    if let Some(ui) = w.upgrade() {
                        ui.global::<Setup>().set_show(false);
                    }
                });
            });
        }
        // Date & time: fill the editor with the current time, apply through the root helper
        {
            let now = Local::now();
            ui.global::<Sys>().set_dt(model(vec![now.year(), now.month() as i32, now.day() as i32, now.hour() as i32, now.minute() as i32]));
        }
        let w = ui.as_weak();
        ui.global::<Sys>().on_set_datetime(move |y, mo, d, h, mi| {
            let stamp = format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:00");
            let ok = sys::helper(&["time", &stamp]);
            if let Some(ui) = w.upgrade() {
                push_clock_force(&ui);
                toast(&ui, if ok { "Date and time set" } else { "Could not set the time" });
            }
        });
        let w = ui.as_weak();
        ui.global::<Sys>().on_set_h24(move |on| {
            set_h24(on);
            if let Some(ui) = w.upgrade() {
                ui.global::<Sys>().set_h24_on(on);
            }
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert("h24".into(), if on { "1" } else { "0" }.into());
                s.store.save();
            }
        });
        let w = ui.as_weak();
        ui.global::<Sys>().on_refresh_log(move || {
            if let Some(ui) = w.upgrade() {
                set_log(&ui, log_lines());
            }
        });
        ui.global::<Sys>().on_preview_tone(|i| play_system(crate::feedback::Sound::Tone(i), 0.7));
        {
            let w = ui.as_weak();
            ui.global::<Sys>().on_preview_alarm(move |i| {
                if let Some(ui) = w.upgrade() {
                    play_system(crate::feedback::Sound::Alarm(i), ui.global::<Sys>().get_alarm_volume().max(0.2));
                }
            });
        }
        // a tap on the gesture strip belongs to what is under it: given back
        // as a press and release there, with the strip out of the way
        let w = ui.as_weak();
        ui.global::<Shell>().on_tap_through(move |x, y| {
            let Some(ui) = w.upgrade() else { return };
            let sh = ui.global::<Shell>();
            if sh.get_gbar_pass() { return; }
            let id = sh.get_app_id();
            let screen = sh.get_screen();
            let w = w.clone();
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                let Some(ui) = w.upgrade() else { return };
                let sh = ui.global::<Shell>();
                if sh.get_screen_off() || sh.get_touch_locked() || sh.get_rotating() || sh.get_screen() != screen || sh.get_app_id() != id { return; }
                use slint::platform::{PointerEventButton, WindowEvent};
                let position = slint::LogicalPosition::new(x, y);
                ui.global::<Shell>().set_gbar_pass(true);
                ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
                ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
                ui.window().dispatch_event(WindowEvent::PointerExited);
                ui.global::<Shell>().set_gbar_pass(false);
            });
        });
        // a short buzz on every tap, unless turned off in Sound & vibration
        ui.global::<Shell>().on_haptic(|| {
            let on = shared().and_then(|st| st.try_borrow().ok().map(|s| s.store.data.prefs.get("p_touchvib").map(|v| v != "0").unwrap_or(true))).unwrap_or(true);
            if on {
                crate::feedback::vibrate(6);
            }
        });
        let w = ui.as_weak();
        ui.global::<Kbd>().on_click(move || {
            if let Some(ui) = w.upgrade() {
                if ui.global::<Sys>().get_kbd_vibrate() {
                    crate::feedback::vibrate(7);
                }
            }
        });
        // Display size: live change of the scale factor, saved in prefs
        let w = ui.as_weak();
        ui.global::<Sys>().on_set_display_size(move |i| {
            let Some(ui) = w.upgrade() else { return };
            apply_display_size(&ui, i);
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert("display_size".into(), i.to_string());
                s.store.save();
            }
            display_size_picked(&ui, i);
        });
        // Independent font size scale (85%..130%), separate from Display size / DPI
        let w = ui.as_weak();
        ui.global::<Sys>().on_set_font_scale(move |v| {
            let Some(ui) = w.upgrade() else { return };
            let sc = v.clamp(0.85, 1.30);
            ui.global::<Style>().set_font_scale(sc);
            ui.global::<Theme>().set_font_scale(sc);
            if let Some(st) = shared() {
                if let Ok(mut s) = st.try_borrow_mut() {
                    s.store.data.prefs.insert("font_scale".into(), format!("{sc:.2}"));
                    s.store.save();
                }
            }
        });
        let w = ui.as_weak();
        ui.global::<Sys>().on_set_screen_timeout(move |i| {
            let Some(ui) = w.upgrade() else { return };
            ui.global::<Sys>().set_screen_timeout(i);
            crate::keys::touch_activity();
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert("screen_timeout".into(), i.to_string());
                s.store.save();
            }
        });
        // The field owning the keyboard publishes its rectangle (tap outside)
        ui.global::<KbField>().on_rect(move |x, y, w, h| kb_set_rect(x, y, w, h));
        ui.global::<KbField>().on_clear(|| kb_clear_rect());
        ui.global::<KbField>().on_dismiss(|| kb_dismiss());
        // Edit bar: Ctrl+A / X / C / V on the focused field (the text input does
        // the selection; the backend keeps the clipboard)
        let w = ui.as_weak();
        ui.global::<Kbd>().on_edit(move |k| {
            if let Some(ui) = w.upgrade() {
                // an outside app (browser page, Android): Ctrl + the key there
                #[cfg(feature = "native")]
                if crate::ctl_wl::edit(&ui, k.as_str()) {
                    return;
                }
                use slint::platform::{Key, WindowEvent};
                let ctrl: slint::SharedString = Key::Control.into();
                ui.window().dispatch_event(WindowEvent::KeyPressed { text: ctrl.clone() });
                ui.window().dispatch_event(WindowEvent::KeyPressed { text: k.clone() });
                ui.window().dispatch_event(WindowEvent::KeyReleased { text: k });
                ui.window().dispatch_event(WindowEvent::KeyReleased { text: ctrl });
            }
        });
        // The keyboard's clipboard: what the shell's fields copy, newest first
        #[cfg(feature = "device")]
        i_slint_backend_linuxkms::set_clipboard_hook(clip_copied);
        let w = ui.as_weak();
        ui.global::<Kbd>().on_paste_clip(move |t| {
            if let Some(ui) = w.upgrade() {
                ui.global::<Kbd>().invoke_key(t);
            }
        });
        // Pinned clipboard snippets (kept in prefs) and one-tap history clear
        let w = ui.as_weak();
        ui.global::<Kbd>().on_pin_latest(move || {
            let Some(ui) = w.upgrade() else { return };
            let Some(t) = clip_latest() else {
                toast(&ui, "Nothing to pin: copy some text first");
                return;
            };
            let list = PINS.with(|p| {
                let mut p = p.borrow_mut();
                p.retain(|x| *x != t);
                p.insert(0, t.clone());
                p.truncate(20);
                p.clone()
            });
            if let Some(st) = shared() {
                if let Ok(mut s) = st.try_borrow_mut() {
                    s.store.data.prefs.insert("clip_pins".into(), list.join("\n"));
                    s.store.save();
                }
            }
            let v: Vec<slint::SharedString> = list.iter().map(|s| s.as_str().into()).collect();
            ui.global::<Kbd>().set_pin_clips(slint::ModelRc::new(slint::VecModel::from(v)));
            toast(&ui, "Clipboard snippet pinned");
        });
        let w = ui.as_weak();
        ui.global::<Kbd>().on_clear_clips(move || {
            let Some(ui) = w.upgrade() else { return };
            CLIPS.with(|c| c.borrow_mut().clear());
            ui.global::<Kbd>().set_clips(slint::ModelRc::new(slint::VecModel::from(Vec::<slint::SharedString>::new())));
            toast(&ui, "Clipboard history cleared");
        });
        let w = ui.as_weak();
        ui.global::<Kbd>().on_unpin_clip(move |c| {
            let Some(ui) = w.upgrade() else { return };
            let c = c.to_string();
            let list = PINS.with(|p| {
                let mut p = p.borrow_mut();
                p.retain(|x| *x != c);
                p.clone()
            });
            if let Some(st) = shared() {
                if let Ok(mut s) = st.try_borrow_mut() {
                    s.store.data.prefs.insert("clip_pins".into(), list.join("\n"));
                    s.store.save();
                }
            }
            let v: Vec<slint::SharedString> = list.iter().map(|s| s.as_str().into()).collect();
            ui.global::<Kbd>().set_pin_clips(slint::ModelRc::new(slint::VecModel::from(v)));
        });
        // On-screen keyboard: Android/Gboard-style multi-language layouts & IMEs
        // (English, Vietnamese Telex/VNI, French AZERTY, German QWERTZ, Spanish,
        // Russian ЙЦУКЕН, Japanese Romaji->Hiragana, Korean 2-Beolsik Hangul).
        thread_local! {
            static IME: std::cell::RefCell<crate::telex::ImeEngine> = std::cell::RefCell::new(crate::telex::ImeEngine::new());
        }
        let w = ui.as_weak();
        ui.global::<Kbd>().on_toggle_vi(move || {
            let Some(ui) = w.upgrade() else { return };
            let cur = ui.global::<Kbd>().get_active_lang().to_string();
            let next = if cur == "vi" || cur == "vi_vni" { "en" } else { "vi" };
            apply_kbd_lang(&ui, next, true);
            IME.with(|t| t.borrow_mut().reset());
        });
        let w = ui.as_weak();
        ui.global::<Kbd>().on_select_lang(move |code| {
            let Some(ui) = w.upgrade() else { return };
            apply_kbd_lang(&ui, code.as_str(), true);
            IME.with(|t| t.borrow_mut().reset());
        });
        let w = ui.as_weak();
        ui.global::<Kbd>().on_cycle_lang(move |dir| {
            let Some(ui) = w.upgrade() else { return };
            let list = kbd_enabled_list();
            if list.len() <= 1 {
                toast(&ui, "Add more keyboard languages in Settings → System → Keyboard");
                return;
            }
            let cur = ui.global::<Kbd>().get_active_lang().to_string();
            let idx = list.iter().position(|c| c == &cur).unwrap_or(0);
            let n = list.len();
            let next_idx = if dir < 0 { (idx + n - 1) % n } else { (idx + 1) % n };
            apply_kbd_lang(&ui, &list[next_idx], true);
            IME.with(|t| t.borrow_mut().reset());
        });
        let w = ui.as_weak();
        ui.global::<Kbd>().on_toggle_lang_pack(move |code, on| {
            let Some(ui) = w.upgrade() else { return };
            let code_s = code.to_string();
            let mut list = kbd_enabled_list();
            if on {
                if !list.iter().any(|c| c == &code_s) {
                    list.push(code_s.clone());
                }
            } else {
                if list.len() <= 1 && list.iter().any(|c| c == &code_s) {
                    toast(&ui, "Keep at least one keyboard language enabled");
                    push_kbd_models(&ui);
                    return;
                }
                list.retain(|c| c != &code_s);
            }
            remember("kbd_langs", list.join(","));
            let cur = ui.global::<Kbd>().get_active_lang().to_string();
            if !list.iter().any(|c| c == &cur) {
                if let Some(first) = list.first() {
                    apply_kbd_lang(&ui, first, false);
                }
            } else {
                push_kbd_models(&ui);
            }
            let spec = crate::telex::kbd_spec(&code_s);
            toast(&ui, &format!("{}: {}", spec.name, if on { "installed" } else { "removed" }));
        });
        let w = ui.as_weak();
        ui.global::<Kbd>().on_set_smart_switch(move |on| {
            let Some(ui) = w.upgrade() else { return };
            ui.global::<Kbd>().set_smart_switch(on);
            remember("kbd_smart", if on { "1" } else { "0" }.into());
        });
        let w = ui.as_weak();
        ui.global::<Kbd>().on_key(move |t| {
            let Some(ui) = w.upgrade() else { return };
            let dispatch_one = |s: SharedString| {
                #[cfg(feature = "native")]
                if crate::ctl_wl::key(&ui, s.as_str()) {
                    return;
                }
                use slint::platform::WindowEvent;
                ui.window().dispatch_event(WindowEvent::KeyPressed { text: s.clone() });
                ui.window().dispatch_event(WindowEvent::KeyReleased { text: s });
            };
            let lang = ui.global::<Kbd>().get_active_lang().to_string();
            let bs_str: SharedString = slint::platform::Key::Backspace.into();
            if t == bs_str {
                let edit = IME.with(|x| x.borrow_mut().backspace(&lang));
                if let Some(ed) = edit {
                    for _ in 0..ed.backspaces {
                        dispatch_one(bs_str.clone());
                    }
                    for ch in ed.insert.chars() {
                        dispatch_one(SharedString::from(ch));
                    }
                    return;
                }
                dispatch_one(t);
                return;
            }
            if matches!(lang.as_str(), "vi" | "vi_vni" | "ja" | "ko") {
                let edit = IME.with(|x| x.borrow_mut().feed(&lang, t.as_str()));
                if let Some(ed) = edit {
                    for _ in 0..ed.backspaces {
                        dispatch_one(bs_str.clone());
                    }
                    for ch in ed.insert.chars() {
                        dispatch_one(SharedString::from(ch));
                    }
                    return;
                }
            } else {
                IME.with(|x| x.borrow_mut().reset());
            }
            dispatch_one(t);
        });
    }
    {
        let s = ui.global::<Sys>();
        s.set_version(VERSION.into());
        if live {
            s.set_model(sys::model().into());
            s.set_kernel(sys::kernel().into());
            if let Some(b) = sys::brightness() {
                s.set_brightness(b);
            }
            if let Some(v) = sys::volume() {
                s.set_volume(v);
            }
        }
        s.set_update_state("Tap Check to look for updates".into());
    }
    push_clock(ui, now);
    if live {
        #[cfg(feature = "native")]
        crate::ctl_wl::start(ui);
        #[cfg(feature = "native")]
        {
            crate::ctl_store::load_prefs(&st.borrow().store.data.prefs);
            crate::ctl_store::wire(ui);
        }
        push_hw(ui);
        st.borrow_mut().entries = crate::files::list(&crate::files::home(), false);
    }
    push_all(ui, &st.borrow());

    // Sistema
    let sysg = ui.global::<Sys>();
    sysg.on_qs_remove(with!(ui, st, |ui, s, id| {
        let mut v = qs_order(&s);
        // at least two tiles stay
        if v.len() > 2 {
            v.retain(|x| x != id.as_str());
            set_qs_order(&mut s, &v);
        }
        push_toggles(&ui, &s);
        if s.live { crate::feedback::vibrate(6); }
    }));
    sysg.on_qs_add(with!(ui, st, |ui, s, id| {
        let mut v = qs_order(&s);
        if !v.iter().any(|x| x == id.as_str()) {
            v.push(id.to_string());
            set_qs_order(&mut s, &v);
        }
        push_toggles(&ui, &s);
        if s.live { crate::feedback::vibrate(6); }
    }));
    sysg.on_qs_move(with!(ui, st, |ui, s, from, to| {
        let mut v = qs_order(&s);
        let (f, t) = (from as usize, to.max(0) as usize);
        if f < v.len() && f != t {
            let x = v.remove(f);
            v.insert(t.min(v.len()), x);
            set_qs_order(&mut s, &v);
        }
        push_toggles(&ui, &s);
    }));
    sysg.on_qs_reset(with!(ui, st, |ui, s| {
        s.store.data.prefs.remove("qs_tiles");
        s.store.save();
        push_toggles(&ui, &s);
    }));
    sysg.on_toggle(with!(ui, st, |ui, s, id| {
        let live = s.live;
        // Android: start or suspend (its state comes back from the readings)
        if id.as_str() == "android" {
            drop(s);
            ui.global::<Sys>().invoke_android_toggle();
            return;
        }
        // Battery Saver: one path for the tile and the Battery page, so both
        // always show the same state
        if id.as_str() == "rot" {
            let on = !s.store.data.prefs.get("autorotate").map(|v| v == "1").unwrap_or(false);
            drop(s);
            crate::ctl_rotate::set(&ui, on);
            toast(&ui, if on { "Auto-rotate ON" } else { "Orientation locked" });
            return;
        }
        if id.as_str() == "alarm" {
            drop(s);
            ui.global::<Shell>().set_controls_open(false);
            ui.global::<Clock>().set_tab(0);
            ui.global::<Shell>().invoke_open_app("clock".into(), 180.0, 60.0, 56.0);
            return;
        }
        if id.as_str() == "abright" {
            let on = !s.store.data.prefs.get("autobright").map(|v| v == "1").unwrap_or(false);
            drop(s);
            crate::ctl_bright::set(&ui, on);
            return;
        }
        if id.as_str() == "detox" {
            drop(s);
            ui.global::<Shell>().set_controls_open(false);
            ui.global::<crate::DetoxG>().invoke_start();
            return;
        }
        if id.as_str() == "night" {
            let on = !s.store.data.prefs.get("nightlight").map(|v| v == "1").unwrap_or(false);
            s.store.data.prefs.insert("nightlight".into(), if on { "1" } else { "0" }.into());
            s.store.save();
            push_toggles(&ui, &s);
            drop(s);
            update_night(&ui);
            toast(&ui, if on { "Night Light ON" } else { "Night Light OFF" });
            return;
        }
        if id.as_str() == "eco" {
            let on = !s.toggles.iter().find(|t| t.id == "eco").map(|t| t.on).unwrap_or(false);
            drop(s);
            set_saver(&ui, on);
            return;
        }
        if id.as_str() == "shot" {
            drop(s);
            ui.global::<Shell>().set_controls_open(false);
            let w = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(240), move || {
                if let Some(ui) = w.upgrade() {
                    take_screenshot(&ui);
                }
            });
            return;
        }
        if id.as_str() == "rec" {
            drop(s);
            crate::ctl_rec::toggle(&ui);
            return;
        }
        if id.as_str() == "caffeine" {
            let on = !ui.global::<Sys>().get_caffeine();
            ui.global::<Sys>().set_caffeine(on);
            push_toggles(&ui, &s);
            drop(s);
            toast(&ui, if on { "Caffeine ON · Screen stays awake" } else { "Caffeine OFF" });
            return;
        }
        if id.as_str() == "gray" {
            drop(s);
            toggle_reading_mode(&ui);
            return;
        }
        if id.as_str() == "tlock" {
            drop(s);
            ui.global::<Shell>().set_controls_open(false);
            ui.global::<Shell>().set_touch_locked(true);
            crate::keys::TOUCH_LOCKED.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(st) = shared() {
                if let Ok(s) = st.try_borrow() {
                    push_toggles(&ui, &s);
                }
            }
            toast(&ui, "Touch locked · Press Vol+ & Vol− to unlock");
            return;
        }
        if id.as_str() == "perf" {
            let next = (ui.global::<Sys>().get_perf_profile() + 1) % 3;
            drop(s);
            set_perf_profile(&ui, next);
            return;
        }
        if id.as_str() == "sleeptimer" {
            let cur = ui.global::<Sys>().get_sleep_timer_min();
            let next = match cur {
                0 => 15,
                1..=15 => 30,
                16..=30 => 45,
                31..=45 => 60,
                _ => 0,
            };
            drop(s);
            set_sleep_timer(&ui, next);
            return;
        }
        if id.as_str() == "clean" {
            drop(s);
            clean_ram(&ui);
            return;
        }
        if id.as_str() == "mini" {
            let cur = ui.global::<Shell>().get_mini_mode();
            ui.global::<Shell>().set_mini_mode(if cur > 0 { 0 } else { 1 });
            ui.global::<Shell>().set_controls_open(false);
            push_toggles(&ui, &s);
            return;
        }
        if id.as_str() == "adblock" {
            let on = !ui.global::<Sys>().get_adblock_on();
            ui.global::<Sys>().set_adblock_on(on);
            s.store.data.prefs.insert("adblock".into(), if on { "1" } else { "0" }.into());
            s.store.save();
            push_toggles(&ui, &s);
            drop(s);
            if live {
                std::thread::spawn(move || {
                    let ok = sys::helper(&["adblock", if on { "on" } else { "off" }]);
                    toast_any(if !ok {
                        "Ad blocker update failed"
                    } else if on {
                        "System ad blocker ON (0 MB RAM)"
                    } else {
                        "System ad blocker OFF"
                    });
                });
            } else {
                toast(&ui, if on { "System ad blocker ON" } else { "System ad blocker OFF" });
            }
            return;
        }
        if id.as_str() == "torcia" && !sys::has_hw_torch() {
            let on = !ui.global::<Shell>().get_screen_torch();
            drop(s);
            set_screen_torch(&ui, on);
            return;
        }
        if matches!(id.as_str(), "wifi" | "dati" | "bt") && s.toggle_on("airplane") {
            drop(s);
            toast(&ui, "Turn off Airplane mode first");
            return;
        }
        if id.as_str() == "airplane" && !s.toggle_on("airplane") {
            for kind in ["wifi", "bt", "dati"] {
                let value = if s.toggle_on(kind) { "1" } else { "0" };
                s.store.data.prefs.insert(format!("t_{kind}"), value.into());
            }
        }
        if let Some(t) = s.toggles.iter_mut().find(|t| t.id == id.as_str()) {
            t.on = !t.on;
            if live {
                match t.id {
                    "torcia" => sys::set_torch(t.on),
                    "eco" => {
                        let arg = if t.on { "on" } else { "off" };
                        std::thread::spawn(move || {
                            sys::helper(&["saver", arg]);
                        });
                    }
                    "gps" => {
                        let on = t.on;
                        std::thread::spawn(move || {
                            crate::modem::set_location(on);
                        });
                    }
                    _ => {}
                }
            }
        }
        // Do Not Disturb, Bluetooth, mobile data, airplane: as you left them
        if matches!(id.as_str(), "wifi" | "bt" | "dati" | "airplane") {
            crate::radios::sync(&s);
        }
        if matches!(id.as_str(), "dnd" | "wifi" | "bt" | "dati" | "airplane" | "gps") {
            let on = s.toggle_on(id.as_str());
            // While airplane mode is on toggle_on() reports Wi-Fi, Bluetooth
            // and data as off. Only the airplane preference is saved then:
            // overwriting the other preferences would lose what to restore.
            if !(matches!(id.as_str(), "wifi" | "bt" | "dati") && s.toggle_on("airplane")) {
                s.store.data.prefs.insert(format!("t_{}", id.as_str()), if on { "1" } else { "0" }.into());
                s.store.save();
            }
        }
        if id.as_str() == "dark" {
            let on = s.toggle_on("dark");
            s.store.data.style.theme_mode = if on { 0 } else { 1 };
            s.store.save();
            crate::ctl_style::apply_from(&ui, &s);
        }
        let tip = match id.as_str() {
            "dnd" => Some(if s.toggle_on("dnd") { "Do Not Disturb ON" } else { "Do Not Disturb OFF" }),
            "airplane" => Some(if s.toggle_on("airplane") { "Turning radios off…" } else { "Restoring radios…" }),
            "gps" => Some(if s.toggle_on("gps") { "Location ON" } else { "Location OFF" }),
            "dati" => Some(if s.toggle_on("dati") { "Requesting mobile data…" } else { "Disconnecting mobile data…" }),
            _ => None,
        };
        push_toggles(&ui, &s);
        if let Some(m) = tip {
            drop(s);
            toast(&ui, m);
        }
    }));
    // Long-press on any Quick Settings tile opens its detailed Settings page or app
    sysg.on_toggle_hold(with!(ui, st, |ui, _s, id| {
        drop(_s);
        let sh = ui.global::<Shell>();
        sh.set_controls_open(false);
        let open_set = |page: &str| {
            ui.global::<Settings>().invoke_open_page(page.into());
            sh.invoke_open_app("settings".into(), 180.0, 80.0, 48.0);
        };
        match id.as_str() {
            "wifi" => open_set("wifi"),
            "bt" => open_set("devices"),
            "dati" | "airplane" => open_set("network"),
            "dnd" => open_set("sound"),
            "dark" => open_set("style"),
            "eco" | "perf" => open_set("battery"),
            "night" => open_set("nightlight"),
            "rot" | "abright" | "gray" | "caffeine" | "sleeptimer" => open_set("display"),
            "gps" => open_set("location"),
            "android" => open_set("android"),
            "detox" => sh.invoke_open_app("detox".into(), 180.0, 80.0, 48.0),
            "alarm" => {
                ui.global::<Clock>().set_tab(0);
                sh.invoke_open_app("clock".into(), 180.0, 80.0, 48.0);
            }
            "shot" | "rec" => sh.invoke_open_app("files".into(), 180.0, 80.0, 48.0),
            "clean" | "adblock" | "mini" | "tlock" => sh.invoke_open_app("gadgets".into(), 180.0, 80.0, 48.0),
            "torcia" => {
                if !sys::has_hw_torch() {
                    set_screen_torch(&ui, true);
                } else {
                    open_set("display");
                }
            }
            _ => open_set(""),
        }
    }));
    sysg.on_brightness_changed(with!(ui, st, |_ui, s, v| {
        if s.live {
            sys_set_brightness(v);
        }
        drop(s);
        crate::ctl_bright::user_moved(v);
        remember("brightness", format!("{:.3}", v));
    }));
    sysg.on_set_charge_limit(with!(ui, st, |ui, _s, lim| {
        drop(_s);
        set_charge_limit(&ui, lim);
    }));
    sysg.on_set_perf_profile(with!(ui, st, |ui, _s, prof| {
        drop(_s);
        set_perf_profile(&ui, prof);
    }));
    sysg.on_set_sleep_timer(with!(ui, st, |ui, _s, mins| {
        drop(_s);
        set_sleep_timer(&ui, mins);
    }));
    sysg.on_clean_ram(with!(ui, st, |ui, _s| {
        drop(_s);
        clean_ram(&ui);
    }));
    ui.global::<Shell>().on_edge_action({
        let w = ui.as_weak();
        move |act| {
            let Some(ui) = w.upgrade() else { return };
            let a = act.as_str();
            if let Some(app) = a.strip_prefix("app:") {
                if app == "terminal" {
                    let cg = ui.global::<crate::CodeG>();
                    cg.set_panel(2);
                    cg.invoke_opened();
                    ui.global::<Shell>().invoke_open_app("code".into(), 180.0, 180.0, 56.0);
                } else {
                    ui.global::<Shell>().invoke_open_app(app.into(), 180.0, 180.0, 56.0);
                }
                return;
            }
            match a {
                "shot" => {
                    let w2 = ui.as_weak();
                    slint::Timer::single_shot(std::time::Duration::from_millis(180), move || {
                        if let Some(ui) = w2.upgrade() {
                            take_screenshot(&ui);
                        }
                    });
                }
                "rec" => crate::ctl_rec::toggle(&ui),
                "rot" => {
                    let on = !ui.global::<Sys>().get_auto_rotate();
                    crate::ctl_rotate::set(&ui, on);
                    toast(&ui, if on { "Auto-rotate ON" } else { "Orientation locked" });
                }
                "torch" => {
                    let sh = ui.global::<Shell>();
                    let on = !sh.get_screen_torch();
                    sh.set_screen_torch(on);
                    if !on {
                        sh.invoke_close_screen_torch();
                    }
                }
                "hud" => {
                    let sysg = ui.global::<Sys>();
                    let on = !sysg.get_perf_hud();
                    sysg.set_perf_hud(on);
                    remember("perf_hud", if on { "1" } else { "0" }.into());
                    toast(&ui, if on { "Live Performance HUD ON" } else { "Live Performance HUD OFF" });
                }
                "boost" => clean_ram(&ui),
                "aod" => {
                    ui.global::<Settings>().invoke_open_page("aod".into());
                    ui.global::<Shell>().invoke_open_app("settings".into(), 180.0, 120.0, 56.0);
                }
                _ => {}
            }
        }
    });
    sysg.on_volume_changed(with!(ui, st, |ui, s, v| {
        drop(s);
        apply_volumes(&ui);
        remember("volume", format!("{:.3}", v));
    }));
    sysg.on_media_volume_changed(with!(ui, st, |ui, s, v| {
        drop(s);
        apply_volumes(&ui);
        remember("media_volume", format!("{:.3}", v));
    }));
    sysg.on_check_update(with!(ui, st, |ui, s| { check_update(&ui, s.live); }));
    sysg.on_install_update(with!(ui, st, |ui, s| { install_update(&ui, s.live); }));
    sysg.on_reboot_now(with!(ui, st, |ui, s| {
        ui.global::<Shell>().set_powering("reboot".into());
        if s.live {
            std::thread::spawn(|| { sys::helper(&["power", "reboot"]); });
        }
    }));
    #[cfg(feature = "native")]
    {
        sysg.set_android_warm(std::path::Path::new(crate::ctl_wl::ANDROID_WARM).exists());
        sysg.on_android_warm_set(with!(ui, st, |ui, s, on| {
            if s.live {
                let ok = crate::system::flag("android-warm", on);
                if !ok {
                    toast(&ui, "Could not change it");
                }
            }
            ui.global::<Sys>().set_android_warm(std::path::Path::new(crate::ctl_wl::ANDROID_WARM).exists() || (!s.live && on));
        }));
    }
    sysg.on_android_toggle(with!(ui, st, |ui, s| {
        if !s.live || !sys::waydroid_installed() {
            toast(&ui, "Android is not part of this system image");
            return;
        }
        let phase = ui.global::<Sys>().get_android_phase();
        if matches!(phase.as_str(), "download" | "setup" | "starting" | "stopping") {
            toast(&ui, "Android is busy, wait a moment");
            return;
        }
        if !android_ready() {
            android_phase(&ui, "download", -1.0, "Starting the download…");
            let legacy = ui.global::<Sys>().get_gtolte() && ui.global::<Sys>().get_android_legacy();
            toast(&ui, "Downloading Android. Follow progress in notifications");
            std::thread::spawn(move || {
                if !sys::helper(&["android", "setup", if legacy { "legacy10" } else { "current" }]) {
                    android_phase_any("failed", -1.0, "Could not start Android setup");
                    return;
                }
                android_setup_watch();
            });
            return;
        }
        let start = !ui.global::<Sys>().get_android_running();
        if start {
            android_phase(&ui, "starting", -1.0, "Starting, about a minute");
            toast(&ui, "Starting Android");
            work_notif("android", "settings", "Android", "Starting…", Some(0.0));
        } else {
            android_phase(&ui, "stopping", -1.0, "Suspending…");
        }
        #[cfg(feature = "native")]
        std::thread::spawn(move || {
            if start {
                crate::ctl_wl::ensure_android();
                let t = std::time::Instant::now();
                let booted = sys::android_booted;
                let mut ok = false;
                while t.elapsed() < std::time::Duration::from_secs(420) {
                    if booted() {
                        ok = true;
                        break;
                    }
                    let p = (t.elapsed().as_secs_f32() / 240.0).min(0.95);
                    work_notif("android", "settings", "Android", "Starting…", Some(p));
                    std::thread::sleep(std::time::Duration::from_secs(4));
                }
                if ok {
                    work_notif("android", "settings", "Android", "Ready: Android apps open at once", None);
                    toast_any("Android is ready");
                } else {
                    work_notif("android", "settings", "Android", crate::system::dev_str("Android did not start. Try again, or restart the phone"), None);
                    toast_any("Android did not start");
                }
            } else {
                sys::helper(&["android", "stop"]);
                let _ = std::process::Command::new("waydroid").args(["session", "stop"]).status();
                toast_any("Android suspended");
            }
            android_phase_any("", -1.0, "");
            refresh_android_now();
        });
    }));

    // App Lock overlay: code accepted (LockAuth already checked it) or cancelled
    ui.global::<Sys>().on_applock_verified({
        let w = ui.as_weak();
        move |code| {
            let Some(ui) = w.upgrade() else { return };
            let ok = crate::ctl_settings::verify_lock_code(code.as_str());
            let pending = APPLOCK_PENDING.with(|p| p.borrow_mut().take());
            ui.global::<Sys>().set_applock_open(false);
            if !ok {
                return;
            }
            let Some((id, x, y, size)) = pending else { return };
            APPLOCK_BYPASS.with(|b| *b.borrow_mut() = Some(id.clone()));
            ui.global::<Shell>().invoke_open_app(id.into(), x, y, size);
        }
    });
    ui.global::<Sys>().on_applock_cancelled(|| {
        APPLOCK_PENDING.with(|p| p.borrow_mut().take());
        APPLOCK_BYPASS.with(|b| b.borrow_mut().take());
    });

    // Shell
    let shell = ui.global::<Shell>();
    shell.on_open_app(with!(ui, st, |ui, s, id, x, y, size| {
        // Guest / Kids profile: hidden apps do not open from anywhere
        if guest_hidden(&s, id.as_str()) {
            drop(s);
            toast(&ui, "Hidden in the Guest / Kids profile");
            return;
        }
        // App Lock: ask for the screen PIN / pattern before opening chosen apps
        if APPLOCK_BYPASS.with(|b| b.borrow_mut().take().as_deref() == Some(id.as_str())) {
            // just unlocked for this open
        } else if let Some((_, name)) = applock_target(&s, id.as_str()) {
            drop(s);
            APPLOCK_PENDING.with(|p| *p.borrow_mut() = Some((id.to_string(), x, y, size)));
            let sysg = ui.global::<Sys>();
            sysg.set_applock_name(name.into());
            sysg.set_applock_open(true);
            return;
        }
        // a website from the home: the browser on that page
        if let Some(url) = crate::ctl_browser::shortcut_url(id.as_str()) {
            drop(s);
            ui.global::<crate::WebG>().invoke_go(url.into());
            ui.global::<Shell>().invoke_open_app("browser".into(), x, y, size);
            return;
        }
        let found = catalog().into_iter().find(|(a, _, _, _)| a == id.as_str()).or_else(|| match id.as_str() {
            "code" => Some(("code".into(), "Code".into(), false, None)),
            "waydroid.fullui" => Some(("waydroid.fullui".into(), "Android Desktop".into(), true, None)),
            "com.android.settings" => Some(("com.android.settings".into(), "Android Settings".into(), true, None)),
            "com.android.documentsui" | "com.google.android.documentsui" => Some((id.to_string(), "Android Files".into(), true, None)),
            _ => None,
        });
        let Some((_, name, android, icon)) = found else { return };
        // the app's own icon on its splash (Android: from the APK)
        match icon.as_deref().and_then(|p| Image::load_from_path(p).ok()) {
            Some(img) => {
                ui.global::<Shell>().set_app_picture(img);
                ui.global::<Shell>().set_app_has_picture(true);
            }
            None => ui.global::<Shell>().set_app_has_picture(false),
        }
        // Files shows what the computer copied over the cable since the last
        // look (MTP writes straight to disk, nothing told the index)
        if s.live && id.as_str() == "files" {
            let w = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(350), move || {
                if let (Some(ui), Some(st)) = (w.upgrade(), shared()) {
                    crate::ctl_files::index(&ui, &st, true);
                }
            });
        }
        let was_recent = s.recents.iter().any(|r| r.id == id.as_str());
        s.recents.retain(|r| r.id != id.as_str());
        crate::ctl_mem::revived(id.as_str());
        s.recents.insert(0, Recent { id: id.to_string(), name, android });
        // Its last picture (if any) carries the opening animation
        {
            let g = ui.global::<Shell>();
            match SHOTS.with(|m| m.borrow().get(id.as_str()).cloned()) {
                Some(img) => { g.set_app_shot(img); g.set_has_app_shot(true); }
                None => g.set_has_app_shot(false),
            }
        }
        // Android apps open through the compositor (ctl_wl): container, session, window
        if id.as_str() == "phone" {
            s.missed = 0;
            push_apps(&ui, &s);
        }
        // Settings: back where you left it (still in the recent apps), or
        // from the top after it was closed
        if id.as_str() == "settings" {
            if was_recent {
                slint::Timer::single_shot(std::time::Duration::from_millis(0), || {
                    if let Some(ui) = ui_handle() {
                        crate::ctl_settings::refresh(&ui);
                    }
                });
            } else {
                crate::ctl_settings::go(&ui, "");
            }
        }
        let g = ui.global::<Shell>();
        g.set_edit_mode(false);
        g.set_from_x(x);
        g.set_from_y(y);
        g.set_from_size(size);
        g.set_from_h(-1.0);
        g.set_app_glyph(glyph(&ui, id.as_str()));
        // Outside app (the browser: Cheip Web)
        #[cfg(feature = "native")]
        if s.live {
            crate::ctl_wl::open(&ui, id.as_str(), android);
        } else {
            g.set_wl_app(false);
        }
        #[cfg(not(feature = "native"))]
        g.set_wl_app(false);
        g.set_app_id(id);
        g.set_controls_open(false);
        g.set_searching(false);
        g.set_screen(ScreenId::Home);
        g.set_app_open(true);
        push_recents(&ui, &s);
        // the open-app line on the home, after the opening animation
        slint::Timer::single_shot(std::time::Duration::from_millis(700), || {
            if let (Some(ui), Some(st)) = (ui_handle(), shared()) {
                if let Ok(s) = st.try_borrow() {
                    push_apps(&ui, &s);
                }
            }
        });
    }));
    shell.on_close_app(with!(ui, st, |ui, s| {
        // Buttons and back: the app is still full screen, take its picture now
        // (the swipe took it when the finger went down)
        if ui.global::<Shell>().get_close_drag() <= 0.0 {
            capture_app(&ui);
        }
        // Always dismiss transient sheets and reset the Settings page/search so reopening never shows a stale popup or page
        crate::ctl_settings::closed(&ui);
        ui.global::<Shell>().set_edge_open(false);
        if ui.global::<Pick>().get_open() {
            ui.global::<Pick>().invoke_cancel();
        }
        ui.global::<Shell>().set_app_open(false);
        #[cfg(feature = "native")]
        crate::ctl_wl::hide(&ui);
        push_recents(&ui, &s);
    }));
    shell.on_close_screen_torch({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                set_screen_torch(&ui, false);
            }
        }
    });
    shell.on_rotate_screen({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                crate::ctl_rotate::rotate_by_hand(&ui);
            }
        }
    });
    shell.on_capture_app({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                capture_app(&ui);
            }
        }
    });
    shell.on_open_notification(with!(ui, st, |ui, s, id| {
        let Some(n) = s.notifs.iter().find(|n| n.id == id).cloned() else { return };
        s.notifs.retain(|x| x.id != id);
        push_notifs(&ui, &s);
        drop(s);
        let g = ui.global::<Shell>();
        g.set_headsup_shown(false);
        g.set_screen(ScreenId::Home);
        if !n.app_id.is_empty() && n.app_id != "system" && n.app_id != "usb" {
            let w = ui.window().size().to_logical(ui.window().scale_factor());
            g.invoke_open_app(n.app_id.clone(), w.width / 2.0 - 28.0, 60.0, 56.0);
            #[cfg(feature = "native")]
            if n.app_id == "novagram" {
                crate::ctl_novagram::open_note(&ui, n.id);
            }
            if n.app_id == "store" && n.app == "App updates" {
                ui.global::<crate::StoreG>().set_tab(0);
                ui.global::<crate::StoreG>().set_updates_open(true);
            }
        } else if n.app_id == "usb" {
            let w = ui.window().size().to_logical(ui.window().scale_factor());
            g.invoke_open_app("settings".into(), w.width / 2.0 - 28.0, 60.0, 56.0);
            ui.global::<Settings>().invoke_open_page("devices".into());
        } else if n.app_id == "system" {
            let w = ui.window().size().to_logical(ui.window().scale_factor());
            g.invoke_open_app("settings".into(), w.width / 2.0 - 28.0, 60.0, 56.0);
            crate::ctl_settings::go(&ui, "update");
        }
    }));
    // answered or played from the shade: the app does it, the card goes
    shell.on_notif_reply(with!(ui, st, |ui, s, id, text| {
        let Some(n) = s.notifs.iter().find(|n| n.id == id).cloned() else { return };
        s.notifs.retain(|x| x.id != id);
        push_notifs(&ui, &s);
        drop(s);
        #[cfg(feature = "native")]
        if n.app_id == "novagram" {
            crate::ctl_novagram::reply(id, &text);
        }
        let _ = (n, text, &ui);
    }));
    shell.on_notif_play(with!(ui, st, |ui, s, id| {
        let Some(n) = s.notifs.iter().find(|n| n.id == id).cloned() else { return };
        drop(s);
        #[cfg(feature = "native")]
        if n.app_id == "novagram" {
            crate::ctl_novagram::play(id);
        }
        let _ = (n, &ui);
    }));
    shell.on_dismiss_notification(with!(ui, st, |ui, s, id| {
        s.notifs.retain(|x| x.id != id);
        push_notifs(&ui, &s);
    }));
    shell.on_clear_notifications(with!(ui, st, |ui, s| {
        s.notifs.clear();
        push_notifs(&ui, &s);
    }));
    shell.on_volume_step(with!(ui, st, |ui, s, d| { volume_step(&ui, &mut s, d); }));
    shell.on_hud_touch(with!(ui, st, |ui, s| { show_hud(&ui, &mut s); }));
    shell.on_demo_call(with!(ui, st, |_ui, _s| {
        let t = slint::Timer::default();
        t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(2000), || {
            let (Some(ui), Some(st)) = (ui_handle(), shared()) else { return };
            let mut s = st.borrow_mut();
            crate::ctl_comm::simulate_incoming(&ui, &mut s, "+393475567788");
        });
        std::mem::forget(t);
    }));
    shell.on_demo_message(with!(ui, st, |_ui, _s| {
        let t = slint::Timer::default();
        t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(2000), || {
            let (Some(ui), Some(st)) = (ui_handle(), shared()) else { return };
            let mut s = st.borrow_mut();
            crate::ctl_comm::simulate_message(&ui, &mut s, "+393331234567", "Are you on the Lumia yet? Send me a screenshot");
        });
        std::mem::forget(t);
    }));
    let sysg2 = ui.global::<Sys>();
    sysg2.on_set_ringer(with!(ui, st, |ui, s, m| {
        ui.global::<Sys>().set_ringer(m);
        apply_volumes(&ui);
        s.store.data.prefs.insert("ringer".into(), m.to_string());
        s.store.save();
        if m == 1 {
            crate::feedback::vibrate(160);
        }
        if ui.global::<Shell>().get_volume_hud() {
            show_hud(&ui, &mut s);
        }
    }));
    sysg2.on_set_ringtone(with!(ui, st, |ui, _s, t| {
        let sys = ui.global::<Sys>();
        sys.set_ringtone(t);
        _s.store.data.prefs.insert("ringtone".into(), t.to_string());
        _s.store.data.prefs.remove("ringtone_custom");
        _s.store.save();
        crate::feedback::stop_custom();
        play_system(crate::feedback::Sound::Ring(t), sys.get_volume().max(0.3));
    }));
    // The big widget
    {
        let sysg = ui.global::<Sys>();
        sysg.on_hero_set(with!(ui, st, |ui, s, on| {
            ui.global::<Sys>().set_w_hero(on);
            s.store.data.prefs.insert("w_hero".into(), if on { "1" } else { "0" }.into());
            s.store.save();
        }));
        sysg.on_hero_toggle(with!(ui, st, |ui, s, kind| {
            let mut v: Vec<String> = s.store.data.prefs.get("hero_items").map(|v| v.split(',').filter(|x| !x.is_empty()).map(String::from).collect()).unwrap_or_else(|| vec!["weather".into(), "alarm".into(), "ram".into()]);
            if let Some(p) = v.iter().position(|x| x == kind.as_str()) {
                v.remove(p);
            } else if v.len() < 3 {
                v.push(kind.to_string());
            } else {
                drop(s);
                toast(&ui, "Three at most: take one off first");
                return;
            }
            s.store.data.prefs.insert("hero_items".into(), v.join(","));
            s.store.save();
            ui.global::<Sys>().set_hero_items(model(v.into_iter().map(SharedString::from).collect()));
        }));
    }
    shell.on_widget_add(with!(ui, st, |ui, s, kind| {
        let mut v = widgets_of(&s);
        if v.len() < 4 && !v.iter().any(|k| k == kind.as_str()) && WIDGET_KINDS.contains(&kind.as_str()) {
            v.push(kind.to_string());
            save_widgets(&mut s, &v);
            ui.global::<Sys>().set_w_show(true);
            s.store.data.prefs.insert("p_w_show".into(), "1".into());
            s.store.save();
            push_widgets(&ui, &s);
            if kind.as_str() == "weather" {
                // fresh numbers, once this callback let go of the state
                slint::Timer::single_shot(std::time::Duration::from_millis(0), || {
                    if let Some(ui) = ui_handle() {
                        crate::ctl_weather::opened(&ui);
                    }
                });
            }
        }
    }));
    shell.on_widget_remove(with!(ui, st, |ui, s, kind| {
        let mut v = widgets_of(&s);
        v.retain(|k| k != kind.as_str());
        save_widgets(&mut s, &v);
        push_widgets(&ui, &s);
    }));
    shell.on_widget_move(with!(ui, st, |ui, s, from, to| {
        let mut v = widgets_of(&s);
        if (from as usize) < v.len() && (to as usize) < v.len() {
            crate::store::move_item(&mut v, from as usize, to as usize);
            save_widgets(&mut s, &v);
            push_widgets(&ui, &s);
        }
    }));
    shell.on_widget_open(with!(ui, st, |ui, s, kind| {
        let (app, page) = match kind.as_str() {
            "ram" | "disk" => ("settings", "storage"),
            "bat" => ("settings", "battery"),
            "weather" => ("weather", ""),
            "music" => ("music", ""),
            "calendar" => ("calendar", ""),
            "alarm" => ("clock", ""),
            _ => ("notes", ""),
        };
        if !catalog().iter().any(|(id, _, _, _)| id == app) {
            toast(&ui, "Add the app from the Store first");
            return;
        }
        drop(s);
        let w = ui.window().size().to_logical(ui.window().scale_factor());
        if app == "clock" {
            ui.global::<Clock>().set_tab(0);
        }
        ui.global::<Shell>().invoke_open_app(app.into(), w.width / 2.0 - 28.0, 200.0, 56.0);
        if !page.is_empty() {
            if let Some(st) = shared() {
                if let Ok(st) = st.try_borrow() {
                    crate::ctl_settings::push_page(&ui, &st, page);
                }
            }
        }
    }));
    shell.on_move_app(with!(ui, st, |ui, s, from, to| {
        if !s.search.is_empty() {
            return;
        }
        let mut ids: Vec<String> = grid_apps(&s).into_iter().map(|(id, _, _, _)| id).collect();
        crate::store::move_item(&mut ids, from as usize, to as usize);
        s.store.data.app_order = ids;
        s.store.save();
        push_apps(&ui, &s);
    }));
    // Folders, like the Pixel launcher
    shell.on_merge_apps(with!(ui, st, |ui, s, from, to| {
        if !s.search.is_empty() {
            return;
        }
        let ids: Vec<String> = grid_apps(&s).into_iter().map(|(id, _, _, _)| id).collect();
        let (Some(a), Some(b)) = (ids.get(from as usize).cloned(), ids.get(to as usize).cloned()) else { return };
        if a == b || a.starts_with("folder.") {
            return;
        }
        if let Some(f) = s.store.data.folders.iter_mut().find(|f| f.id == b) {
            if !f.apps.contains(&a) {
                f.apps.push(a.clone());
            }
        } else {
            let n = (1..).find(|n| !s.store.data.folders.iter().any(|f| f.id == format!("folder.{n}"))).unwrap_or(1);
            let id = format!("folder.{n}");
            let name = folder_name(&a, &b);
            // the folder takes the place of the app it was dropped on
            let mut order = ids.clone();
            if let Some(p) = order.iter().position(|x| *x == b) {
                order[p] = id.clone();
            }
            s.store.data.app_order = order;
            s.store.data.folders.push(crate::store::Folder { id, name, apps: vec![b, a.clone()] });
        }
        s.store.data.app_order.retain(|x| *x != a);
        s.store.save();
        crate::feedback::vibrate(12);
        push_apps(&ui, &s);
    }));
    shell.on_open_folder(with!(ui, st, |ui, s, id| {
        let cat = catalog();
        let Some(f) = live_folders(&s, &cat).into_iter().find(|f| f.id == id.as_str()) else { return };
        let apps: Vec<AppEntry> = f
            .apps
            .iter()
            .filter_map(|a| cat.iter().find(|(c, _, _, _)| c == a))
            .map(|(a, n, an, icon)| entry(&ui, &s, a, n, *an, icon.clone()))
            .collect();
        let g = ui.global::<Shell>();
        g.set_folder_id(f.id.into());
        g.set_folder_name(f.name.into());
        g.set_folder_apps(model(apps));
        g.set_folder_open(true);
    }));
    shell.on_rename_folder(with!(ui, st, |ui, s, id, name| {
        let name = name.trim();
        if let Some(f) = s.store.data.folders.iter_mut().find(|f| f.id == id.as_str()) {
            f.name = if name.is_empty() { "Folder".into() } else { name.to_string() };
            ui.global::<Shell>().set_folder_name(f.name.clone().into());
        }
        s.store.save();
        push_apps(&ui, &s);
    }));
    shell.on_folder_delete(with!(ui, st, |ui, s, fid| {
        let apps = s.store.data.folders.iter().find(|f| f.id == fid.as_str()).map(|f| f.apps.clone()).unwrap_or_default();
        s.store.data.folders.retain(|f| f.id != fid.as_str());
        match s.store.data.app_order.iter().position(|x| *x == fid.as_str()) {
            Some(p) => {
                s.store.data.app_order.splice(p..p + 1, apps);
            }
            None => s.store.data.app_order.extend(apps),
        }
        ui.global::<Shell>().set_folder_open(false);
        s.store.save();
        push_apps(&ui, &s);
    }));
    shell.on_folder_remove(with!(ui, st, |ui, s, app| {
        let fid = ui.global::<Shell>().get_folder_id().to_string();
        let mut left = 0;
        if let Some(f) = s.store.data.folders.iter_mut().find(|f| f.id == fid) {
            f.apps.retain(|a| *a != app.as_str());
            left = f.apps.len();
        }
        // back on the home, right after the folder
        let pos = s.store.data.app_order.iter().position(|x| *x == fid).map(|p| p + 1).unwrap_or(s.store.data.app_order.len());
        s.store.data.app_order.insert(pos, app.to_string());
        if left < 2 {
            // one app left: the folder goes, the app takes its place
            let last = s.store.data.folders.iter().find(|f| f.id == fid).and_then(|f| f.apps.first().cloned());
            s.store.data.folders.retain(|f| f.id != fid);
            if let Some(p) = s.store.data.app_order.iter().position(|x| *x == fid) {
                match last {
                    Some(l) => s.store.data.app_order[p] = l,
                    None => {
                        s.store.data.app_order.remove(p);
                    }
                }
            }
            ui.global::<Shell>().set_folder_open(false);
        }
        s.store.save();
        push_apps(&ui, &s);
        if left >= 2 {
            drop(s);
            ui.global::<Shell>().invoke_open_folder(fid.into());
        }
    }));
    shell.on_pin(with!(ui, st, |ui, s, id| {
        if s.store.data.dock.len() < crate::store::DOCK_MAX && !s.store.data.dock.iter().any(|d| d == id.as_str()) {
            s.store.data.dock.push(id.to_string());
            s.store.save();
        }
        push_apps(&ui, &s);
    }));
    shell.on_dock_move(with!(ui, st, |ui, s, from, to| {
        let n = s.store.data.dock.len() as i32;
        if from < 0 || to < 0 || from >= n || to >= n || from == to {
            return;
        }
        let id = s.store.data.dock.remove(from as usize);
        s.store.data.dock.insert(to as usize, id);
        s.store.save();
        push_apps(&ui, &s);
    }));
    shell.on_unpin(with!(ui, st, |ui, s, id| {
        s.store.data.dock.retain(|d| d != id.as_str());
        if !s.store.data.app_order.iter().any(|o| o == id.as_str()) {
            s.store.data.app_order.push(id.to_string());
        }
        s.store.save();
        push_apps(&ui, &s);
    }));
    shell.on_app_info(with!(ui, st, |ui, s, id| {
        // Cheip apps: their own options and info page, over the home
        if SYSTEM_APPS.iter().any(|a| a.0 == id.as_str()) {
            drop(s);
            crate::ctl_appopts::show(&ui, id.as_str());
            return;
        }
        let Some((_, name, android, _)) = catalog().into_iter().find(|(a, _, _, _)| a == id.as_str()) else { return };
        let set = ui.global::<Settings>();
        set.set_info_id(id.clone());
        set.set_info_name(name.into());
        set.set_info_android(android);
        set.set_info_kind((if android { "Android app" } else if id.as_str().starts_with("linux.") { "Linux app" } else { "System app" }).into());
        set.set_info_glyph(glyph(&ui, &id));
        drop(s);
        let w = ui.window().size().to_logical(ui.window().scale_factor());
        ui.global::<Shell>().invoke_open_app("settings".into(), w.width / 2.0 - 28.0, w.height / 2.0 - 28.0, 56.0);
        ui.global::<Settings>().invoke_open_page("appinfo".into());
    }));
    shell.on_uninstall(with!(ui, st, |ui, s, id| {
        if id.starts_with("web:") {
            crate::ctl_browser::remove_shortcut(id.as_str());
            s.store.data.dock.retain(|d| d != id.as_str());
            s.store.data.app_order.retain(|d| d != id.as_str());
            s.store.save();
            push_apps(&ui, &s);
            return;
        }
        let system = SYSTEM_APPS.iter().any(|(a, _, _)| *a == id.as_str());
        if system {
            // a Cheip app: off the home, back from the Store (Cheip tab)
            drop(s);
            if !FIXED_APPS.contains(&id.as_str()) {
                #[cfg(feature = "native")]
                crate::ctl_store::remove_system(&ui, id.as_str());
            }
        } else if s.live && id.starts_with("linux.") {
            drop(s);
            #[cfg(feature = "native")]
            crate::ctl_store::uninstall_linux(id.as_str());
        } else if s.live {
            // the real removal runs in the background with its own feedback
            drop(s);
            #[cfg(feature = "native")]
            crate::ctl_store::uninstall_android(id.as_str());
        } else {
            remove_demo_android(&id);
            s.store.data.app_order.retain(|o| o != id.as_str());
            s.store.data.dock.retain(|d| d != id.as_str());
            s.recents.retain(|r| r.id != id.as_str());
            s.store.save();
            push_apps(&ui, &s);
            push_recents(&ui, &s);
        }
        let set = ui.global::<Settings>();
        if set.get_info_id() == id {
            crate::ctl_settings::go(&ui, "");
            ui.global::<Shell>().set_app_open(false);
        }
    }));
    shell.on_power_action(|id| {
        match id.as_str() {
            // the dark screen with the wheel first, the helper off the UI
            // thread (it saves the boot files before the power goes)
            "off" | "reboot" => {
                let how = if id.as_str() == "off" { "off" } else { "reboot" };
                if let Some(ui) = ui_handle() {
                    ui.global::<Shell>().set_powering(how.into());
                }
                std::thread::spawn(move || { sys::helper(&["power", how]); });
            }
            _ => on_key(crate::keys::Key::Power),
        }
    });
    shell.on_unlock(with!(ui, st, |ui, _s| {
        ui.global::<Shell>().set_screen(ScreenId::Home);
        if ui.global::<Sys>().get_snd_lock() && ui.global::<Sys>().get_ringer() == 0 {
            play_system(crate::feedback::Sound::Unlock, 0.4);
        }
    }));
    // Double-tap: turns off the screen when awake; wakes and unlocks (if no PIN/pattern) when off
    shell.on_screen_tap(move |x, y| {
        thread_local! {
            static DT: std::cell::Cell<DoubleTapState> = const { std::cell::Cell::new(DoubleTapState::new()) };
        }
        let now = crate::keys::mono_ms();
        let Some(ui) = ui_handle() else { return };
        let was_off = ui.global::<Shell>().get_screen_off();
        if !was_off && (crate::ctl_rotate::recently_rotated(550) || crate::ctl_rotate::in_motion()) {
            DT.with(|c| c.set(DoubleTapState::new()));
            return;
        }
        let fired = DT.with(|c| {
            let mut d = c.get();
            if d.off != was_off {
                d.last_tap_ms = 0;
                d.off = was_off;
            }
            let ok = d.tap(now, x, y);
            c.set(d);
            ok
        });
        let sysg = ui.global::<Sys>();
        if !fired {
            // Single tap on off screen: glance Smart AOD for 12s (pocket-safe)
            if was_off && sysg.get_smart_aod() {
                enter_aod(&ui, 12);
            }
            return;
        }
        if was_off {
            if !sysg.get_double_tap_wake() {
                return;
            }
            // Smart Pocket Mode: one-shot proximity check blocks accidental wake when covered
            let live = shared().map(|s| s.borrow().live).unwrap_or(false);
            if live && sysg.get_has_pocket_sensor() && sysg.get_pocket_mode() && sys::proximity_near() {
                return;
            }
        } else if !sysg.get_double_tap_sleep() {
            return;
        }
        // Double-tap wakes onto the Lock Screen (never bypasses Lock Screen) or sleeps the screen
        on_key(crate::keys::Key::Power);
    });
    shell.on_unlock_touch(with!(ui, st, |ui, s| {
        ui.global::<Shell>().set_touch_locked(false);
        crate::keys::TOUCH_LOCKED.store(false, std::sync::atomic::Ordering::SeqCst);
        push_toggles(&ui, &s);
        crate::feedback::vibrate(25);
        toast(&ui, "Touch unlocked");
    }));
    shell.on_rot_hint_apply(with!(ui, st, |ui, _s| {
        drop(_s);
        crate::ctl_rotate::apply_hint(&ui);
    }));
    shell.on_standby_exit(with!(ui, st, |ui, _s| {
        drop(_s);
        exit_standby(&ui);
    }));
    shell.on_standby_launch(with!(ui, st, |ui, _s, photos| {
        drop(_s);
        enter_standby(&ui, photos);
    }));
    shell.on_mini_note_changed(|txt| {
        remember("mini_note", txt.to_string());
    });
    shell.on_mini_note_save(with!(ui, st, |ui, s| {
        let body = ui.global::<Shell>().get_mini_note().to_string();
        if body.trim().is_empty() {
            return;
        }
        let now_ts = chrono::Local::now().timestamp();
        s.store.upsert_note(-1, "Quick note", &body, now_ts);
        s.store.save();
        push_notes(&ui, &s);
        toast(&ui, "Saved to Notes");
    }));
    shell.on_search(with!(ui, st, |ui, s, q| {
        s.search = q.to_string();
        push_apps(&ui, &s);
    }));
    shell.on_refresh_mem(with!(ui, st, |ui, s| { crate::ctl_mem::refresh(&ui, &s); }));
    shell.on_close_recent(with!(ui, st, |ui, s, id| {
        if let Some(r) = s.recents.iter().find(|r| r.id == id.as_str()) {
            crate::ctl_mem::closed(&[(r.id.clone(), r.android)], s.live);
        }
        // closing the player app stops the sound and takes it out of the shade
        if matches!(id.as_str(), "music" | "radio") && !s.recents.iter().any(|r| r.id != id.as_str() && matches!(r.id.as_str(), "music" | "radio")) {
            let w = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
                if let Some(ui) = w.upgrade() {
                    ui.global::<crate::Audio>().invoke_stop();
                }
            });
        }
        // Closing from the recent apps ends the app and frees its memory
        #[cfg(feature = "native")]
        if s.live {
            if s.recents.iter().any(|r| r.id == id.as_str() && r.android) {
                let last = !s.recents.iter().any(|r| r.android && r.id != id.as_str());
                crate::ctl_wl::stop_android_apps(vec![id.to_string()], last);
            } else {
                crate::ctl_wl::kill_app(id.as_str());
            }
        }
        s.recents.retain(|r| r.id != id.as_str());
        SHOTS.with(|m| m.borrow_mut().remove(id.as_str()));
        push_recents(&ui, &s);
        push_apps(&ui, &s);
    }));
    shell.on_close_all(with!(ui, st, |ui, s| {
        let gone: Vec<(String, bool)> = s.recents.iter().map(|r| (r.id.clone(), r.android)).collect();
        crate::ctl_mem::closed(&gone, s.live);
        if s.recents.iter().any(|r| matches!(r.id.as_str(), "music" | "radio")) {
            let w = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
                if let Some(ui) = w.upgrade() {
                    ui.global::<crate::Audio>().invoke_stop();
                }
            });
        }
        #[cfg(feature = "native")]
        if s.live {
            let android: Vec<String> = s.recents.iter().filter(|r| r.android).map(|r| r.id.clone()).collect();
            if !android.is_empty() {
                crate::ctl_wl::stop_android_apps(android, true);
            }
            for r in s.recents.iter().filter(|r| !r.android) {
                crate::ctl_wl::kill_app(&r.id);
            }
        }
        s.recents.clear();
        SHOTS.with(|m| m.borrow_mut().clear());
        push_recents(&ui, &s);
        push_apps(&ui, &s);
        ui.global::<Shell>().set_screen(ScreenId::Home);
    }));

    // Calendario
    let calg = ui.global::<Cal>();
    calg.on_prev_month(with!(ui, st, |ui, s| {
        (s.cal_year, s.cal_month) = cal::shift_month(s.cal_year, s.cal_month, -1);
        s.cal_sel = 1;
        push_calendar(&ui, &s);
    }));
    calg.on_next_month(with!(ui, st, |ui, s| {
        (s.cal_year, s.cal_month) = cal::shift_month(s.cal_year, s.cal_month, 1);
        s.cal_sel = 1;
        push_calendar(&ui, &s);
    }));
    calg.on_select(with!(ui, st, |ui, s, d| {
        s.cal_sel = d.max(1) as u32;
        push_calendar(&ui, &s);
    }));
    calg.on_today(with!(ui, st, |ui, s| {
        s.cal_year = s.today.year();
        s.cal_month = s.today.month();
        s.cal_sel = s.today.day();
        push_calendar(&ui, &s);
    }));
    calg.on_save_event(with!(ui, st, |ui, s, id, time, title, remind| {
        let title = title.trim().to_string();
        if title.is_empty() {
            drop(s);
            toast(&ui, "Give the event a title");
            return;
        }
        let r = REMIND_MINUTES[remind.clamp(0, 3) as usize];
        let time = cal::normalize_time(&time);
        if id < 0 {
            let date = cal::iso(s.cal_year, s.cal_month, s.cal_sel);
            s.store.add_event_full(&date, &time, &title, r);
            s.store.data.prefs.insert("cal_remind".into(), remind.clamp(0, 3).to_string());
        } else {
            s.store.update_event(id as i64, &time, &title, r);
        }
        s.store.save();
        push_calendar(&ui, &s);
    }));
    calg.on_delete_event(with!(ui, st, |ui, s, id| {
        if s.store.delete_event(id as i64) {
            s.store.save();
            push_calendar(&ui, &s);
            drop(s);
            toast(&ui, "Event deleted");
        }
    }));
    calg.on_add_event(with!(ui, st, |ui, s, time, title| {
        let title = title.trim().to_string();
        if title.is_empty() {
            return;
        }
        let date = cal::iso(s.cal_year, s.cal_month, s.cal_sel);
        s.store.add_event(&date, &cal::normalize_time(&time), &title);
        s.store.save();
        push_calendar(&ui, &s);
    }));

    // Calcolatrice
    {
        let calc = std::rc::Rc::new(std::cell::RefCell::new(crate::calc::Calc::default()));
        let w = ui.as_weak();
        ui.global::<Calc>().on_key(move |k| {
            let Some(ui) = w.upgrade() else { return };
            let mut c = calc.borrow_mut();
            c.key(&k);
            let g = ui.global::<Calc>();
            g.set_expr(c.expr.clone().into());
            g.set_result(c.result.clone().into());
            if ui.global::<Sys>().get_kbd_vibrate() {
                crate::feedback::vibrate(7);
            }
        });
    }

    // Note
    let notes = ui.global::<Notes>();
    notes.on_set_filter(with!(ui, st, |ui, s, f| {
        s.note_filter = f;
        push_notes(&ui, &s);
    }));
    notes.on_save(with!(ui, st, |ui, s, id, title, body| {
        let title = if title.trim().is_empty() { SharedString::from("Untitled") } else { title };
        s.store.upsert_note(id, &title, &body, Local::now().timestamp());
        s.store.save();
        push_notes(&ui, &s);
    }));
    notes.on_toggle_pin(with!(ui, st, |ui, s, id| {
        s.store.toggle_pin(id);
        s.store.save();
        push_notes(&ui, &s);
    }));
    notes.on_remove(with!(ui, st, |ui, s, id| {
        s.store.remove_note(id);
        s.store.save();
        push_notes(&ui, &s);
    }));
    notes.on_open(with!(ui, st, |ui, s, id| {
        push_open_note(&ui, &s, id);
    }));
    {
        let w = ui.as_weak();
        let st2 = st.clone();
        notes.on_new_list(move || {
            let Some(ui) = w.upgrade() else { return -1 };
            let mut s = st2.borrow_mut();
            let id = s.store.new_checklist(Local::now().timestamp());
            s.store.save();
            push_open_note(&ui, &s, id);
            push_notes(&ui, &s);
            id
        });
    }
    notes.on_set_title(with!(ui, st, |ui, s, id, title| {
        s.store.set_note_title(id, title.trim(), Local::now().timestamp());
        s.store.save();
        push_notes(&ui, &s);
    }));
    notes.on_add_item(with!(ui, st, |ui, s, id, text| {
        s.store.check_add(id, &text, Local::now().timestamp());
        s.store.save();
        push_open_note(&ui, &s, id);
        push_notes(&ui, &s);
    }));
    notes.on_toggle_item(with!(ui, st, |ui, s, id, idx| {
        s.store.check_toggle(id, idx.max(0) as usize, Local::now().timestamp());
        s.store.save();
        push_open_note(&ui, &s, id);
        push_notes(&ui, &s);
    }));
    notes.on_edit_item(with!(ui, st, |ui, s, id, idx, text| {
        let same = s.store.note(id).and_then(|n| n.items.get(idx.max(0) as usize)).is_some_and(|c| c.text == text.trim());
        if same {
            return;
        }
        s.store.check_edit(id, idx.max(0) as usize, &text, Local::now().timestamp());
        s.store.save();
        push_open_note(&ui, &s, id);
        push_notes(&ui, &s);
    }));
    notes.on_delete_item(with!(ui, st, |ui, s, id, idx| {
        s.store.check_remove(id, idx.max(0) as usize, Local::now().timestamp());
        s.store.save();
        push_open_note(&ui, &s, id);
        push_notes(&ui, &s);
    }));
    notes.on_close_list(with!(ui, st, |ui, s, id| {
        let empty = s.store.note(id).is_some_and(|n| n.title.trim().is_empty() && n.items.is_empty());
        if empty {
            s.store.remove_note(id);
        } else if s.store.note(id).is_some_and(|n| n.title.trim().is_empty()) {
            s.store.set_note_title(id, "Checklist", Local::now().timestamp());
        }
        s.store.save();
        push_notes(&ui, &s);
    }));

    // Camera: the sensors libcamera can drive (none on the Lumias in mainline)
    #[cfg(feature = "native")]
    crate::ctl_camera::wire(ui, live);
    #[cfg(not(feature = "native"))]
    ui.global::<Cam>().set_available(false);

    crate::ctl_comm::wire(ui, &st);
    crate::ctl_comm::wire_sim(ui);
    crate::ctl_web::wire(ui, &st);
    crate::ctl_files::wire(ui, &st);
    crate::ctl_settings::wire(ui, &st);
    crate::ctl_files::wire_apk(ui, &st);
    crate::ctl_style::wire(ui, &st);
    crate::ctl_clock::wire(ui, &st);
    crate::ctl_detox::wire(ui, &st);
    crate::ctl_share::wire(ui, &st);
    crate::ctl_games::wire(ui, &st);
    crate::ctl_appopts::wire(ui, &st);
    crate::ctl_weather::wire(ui, &st);
    #[cfg(not(target_arch = "wasm32"))]
    if live {
        crate::ctl_remote::wire(ui, &st);
    }
    #[cfg(feature = "native")]
    crate::ctl_mail::wire(ui, &st);
    #[cfg(feature = "native")]
    crate::ctl_novagram::wire(ui);
    #[cfg(feature = "native")]
    crate::ctl_maps::wire(ui);
    #[cfg(feature = "native")]
    crate::ctl_code::wire(ui);
    crate::ctl_audio::wire(ui, &st);
    #[cfg(feature = "native")]
    crate::ctl_browser::wire(ui);
    #[cfg(feature = "native")]
    crate::ctl_pick::wire(ui);
    ui.global::<Sys>().on_standby_pick(|id| {
        let Some(ui) = ui_handle() else { return };
        let Some(st) = shared() else { return };
        {
            let Ok(mut s) = st.try_borrow_mut() else { return };
            let mut keep = standby_keep(&s);
            if matches!(id.as_str(), "phone" | "messages") {
                return;
            }
            if let Some(p) = keep.iter().position(|x| x.as_str() == id.as_str()) {
                keep.remove(p);
            } else {
                keep.push(id.to_string());
            }
            s.store.data.prefs.insert("standby_keep".into(), keep.join(","));
            s.store.save();
        }
        push_standby(&ui);
    });
    push_standby(ui);
    crate::ctl_battery::start();
    // device tree settings on test (deep sleep, graphics overclock): ten
    // minutes up and they are kept; and a read only scan of the I2C buses
    // for the phone report (where the light sensor sits)
    if st.borrow().live {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(40));
            sys::helper(&["i2cscan"]);
            let pending = ["ds-booted", "oc-gpu-booted"].iter().any(|f| std::path::Path::new(&format!("/var/lib/cheip/{f}")).exists());
            if pending {
                std::thread::sleep(std::time::Duration::from_secs(560));
                sys::helper(&["stable"]);
            }
        });
    }
    {
        let s = st.borrow();
        let h24 = s.store.data.prefs.get("h24").map(|v| v == "1").unwrap_or(true);
        set_h24(h24);
        ui.global::<Sys>().set_h24_on(h24);
        let size = s.store.data.prefs.get("display_size").and_then(|v| v.parse().ok()).unwrap_or(1);
        // the saved display size, and whether this is a phone or a tablet
        apply_display_size(ui, size);
        let timeout = s.store.data.prefs.get("screen_timeout").and_then(|v| v.parse().ok()).unwrap_or(1);
        ui.global::<Sys>().set_screen_timeout(timeout);
        if s.store.data.prefs.get("noanim").map(|v| v == "1").unwrap_or(false) {
            set_no_anim_pref(ui, true);
        }
        // Android-style animation scale (0.0 / 0.5 / 1.0 / 1.5 / 2.0)
        if let Some(sc) = s.store.data.prefs.get("anim_scale").and_then(|v| v.parse::<f32>().ok()) {
            ui.global::<Theme>().set_anim_scale(sc.clamp(0.0, 2.0));
        }
        // Flat shadows: default ON on SM-T295 (Adreno 504 sysmem) to eliminate GPU blur stalls
        let default_flat = crate::update::is_gtolte_device();
        let flat = s.store.data.prefs.get("flat").map(|v| v == "1").unwrap_or(default_flat);
        ui.global::<Theme>().set_flat(flat);
        ui.global::<Style>().set_labels(s.store.data.prefs.get("labels").map(|v| v == "1").unwrap_or(true));
        // Battery Saver as the system left it (it survives a reboot)
        let saver = s.live && sys::saver_on();
        drop(s);
        if let Ok(mut s) = st.try_borrow_mut() {
            if let Some(t) = s.toggles.iter_mut().find(|t| t.id == "eco") {
                t.on = saver;
            }
            // 0.6.12: the new tiles join an arranged shade once
            if !s.store.data.prefs.contains_key("qs_612") {
                if let Some(v) = s.store.data.prefs.get("qs_tiles").cloned() {
                    let mut v: Vec<String> = v.split(',').map(String::from).collect();
                    for id in ["rot", "abright", "detox"] {
                        if !v.iter().any(|x| x == id) {
                            v.push(id.into());
                        }
                    }
                    s.store.data.prefs.insert("qs_tiles".into(), v.join(","));
                }
                s.store.data.prefs.insert("qs_612".into(), "1".into());
                s.store.save();
            }
            // SM-T295 super-tablet tiles migration: append new quick actions once
            if !s.store.data.prefs.contains_key("qs_gtolte_v1") {
                if let Some(v) = s.store.data.prefs.get("qs_tiles").cloned() {
                    let mut v: Vec<String> = v.split(',').map(String::from).collect();
                    for id in ["shot", "rec", "caffeine", "gray", "tlock", "perf", "sleeptimer", "clean", "mini", "adblock"] {
                        if !v.iter().any(|x| x == id) {
                            v.push(id.into());
                        }
                    }
                    s.store.data.prefs.insert("qs_tiles".into(), v.join(","));
                }
                s.store.data.prefs.insert("qs_gtolte_v1".into(), "1".into());
                s.store.save();
            }
            // Pin Gadgets app near the front of Home (right next to Settings) on upgrade
            if !s.store.data.prefs.contains_key("home_gadgets_v1") {
                if !s.store.data.app_order.is_empty() && !s.store.data.app_order.iter().any(|x| x == "gadgets") {
                    let pos = 1.min(s.store.data.app_order.len());
                    s.store.data.app_order.insert(pos, "gadgets".into());
                }
                s.store.data.prefs.insert("home_gadgets_v1".into(), "1".into());
                s.store.save();
            }
        }
        ui.global::<Sys>().set_eco_on(saver);
        let s = st.borrow();
        if let Some(c) = s.store.data.prefs.get("weather_city") {
            ui.global::<Sys>().set_weather_city(c.clone().into());
            if let Ok(mut g) = WEATHER_CITY.lock() { *g = c.clone(); }
        }
        for (k, v) in s.store.data.prefs.iter() {
            if let (Some(name), Ok(v)) = (k.strip_prefix("p_"), v.parse::<i32>()) {
                set_pref_ui(ui, name, v);
            }
        }
        // Sound mode, ringtone, volume and brightness as you left them
        let sysg = ui.global::<Sys>();
        let pf = |k: &str| s.store.data.prefs.get(k).and_then(|v| v.parse::<f32>().ok());
        if let Some(r) = pf("ringer") {
            sysg.set_ringer(r as i32);
        }
        if let Some(v) = pf("alarm_vol") {
            sysg.set_alarm_volume((v as f32 / 100.0).clamp(0.05, 1.0));
        }
        if let Some(v) = pf("alarm_tone") {
            sysg.set_alarm_tone((v as i32).clamp(0, 2));
        }
        if let Some(r) = pf("ringtone") {
            sysg.set_ringtone(r as i32);
        }
        if let Some(v) = pf("volume") {
            sysg.set_volume(v);
        }
        sysg.set_w_hero(pf("w_hero").map(|v| v > 0.5).unwrap_or(false));
        if let Some(v) = s.store.data.prefs.get("hero_items") {
            sysg.set_hero_items(model(v.split(',').filter(|x| !x.is_empty()).map(SharedString::from).collect()));
        }
        let rot = pf("autorotate").map(|v| v > 0.5).unwrap_or(false);
        let smart_rot = pf("smart_rotate").map(|v| v > 0.5).unwrap_or(true);
        sysg.set_auto_rotate(rot);
        sysg.set_smart_rotate(smart_rot);
        sysg.set_show_battery_pct(pf("bat_pct").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_double_tap_sleep(pf("dt_sleep").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_double_tap_wake(pf("dt_wake").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_pocket_mode(pf("pocket_mode").map(|v| v > 0.5).unwrap_or(true));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let usable = sys::has_proximity_readout();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<Sys>().set_has_pocket_sensor(usable);
                    }
                });
            });
        }
        let vol_skip = pf("vol_skip").map(|v| v > 0.5).unwrap_or(true);
        sysg.set_vol_skip(vol_skip);
        crate::keys::VOL_SKIP_ON.store(vol_skip, std::sync::atomic::Ordering::Relaxed);
        let tf_shot = pf("three_finger_shot").map(|v| v > 0.5).unwrap_or(true);
        sysg.set_three_finger_shot(tf_shot);
        #[cfg(feature = "native")]
        crate::ctl_wl::THREE_FINGER_SHOT_ON.store(tf_shot, std::sync::atomic::Ordering::Relaxed);
        sysg.set_standby_desk(pf("standby_desk").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_standby_photos(pf("standby_photos").map(|v| v > 0.5).unwrap_or(false));
        sysg.set_smart_aod(pf("smart_aod").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_aod_media(pf("aod_media").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_aod_weather(pf("aod_weather").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_aod_notifs(pf("aod_notifs").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_edge_panel(pf("edge_panel").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_perf_hud(pf("perf_hud").map(|v| v > 0.5).unwrap_or(false));
        sysg.set_extra_dim(pf("extra_dim").map(|v| v > 0.5).unwrap_or(false));
        sysg.set_layout_bounds(pf("layout_bounds").map(|v| v > 0.5).unwrap_or(false));
        sysg.set_show_fps(pf("fps").map(|v| v > 0.5).unwrap_or(false));
        let show_taps = pf("show_taps").map(|v| v > 0.5).unwrap_or(false);
        sysg.set_show_taps(show_taps);
        SHOW_TAPS_ON.store(show_taps, std::sync::atomic::Ordering::Relaxed);
        sysg.set_net_speed_on(pf("net_speed").map(|v| v > 0.5).unwrap_or(false));
        sysg.set_edge_light_on(pf("edge_light").map(|v| v > 0.5).unwrap_or(false));
        if let Some(fs) = pf("font_scale") {
            let fs = fs.clamp(0.85, 1.30);
            ui.global::<Style>().set_font_scale(fs);
            ui.global::<Theme>().set_font_scale(fs);
        }
        ui.global::<Style>().set_bold_text(pf("bold_text").map(|v| v > 0.5).unwrap_or(false));
        sysg.set_bedtime_on(pf("bedtime").map(|v| v > 0.5).unwrap_or(false));
        let ah = pf("android_autohib").map(|v| v > 0.5).unwrap_or(true);
        sysg.set_android_autohib(ah);
        #[cfg(feature = "native")]
        crate::ctl_wl::AUTO_HIBERNATE.store(ah, std::sync::atomic::Ordering::Relaxed);
        sysg.set_adblock_on(pf("adblock").map(|v| v > 0.5).unwrap_or(false) || std::path::Path::new("/var/lib/cheip/adblock-on").exists());
        sysg.set_charge_limit(pf("charge_limit").map(|v| v as i32).unwrap_or(0));
        sysg.set_perf_profile(pf("perf_profile").map(|v| (v as i32).clamp(0, 2)).unwrap_or(1));
        let kbd_smart = pf("kbd_smart").map(|v| v > 0.5).unwrap_or(true);
        ui.global::<Kbd>().set_smart_switch(kbd_smart);
        let init_lang = s
            .store
            .data
            .prefs
            .get("kbd_active")
            .cloned()
            .unwrap_or_else(|| {
                if pf("kbd_vi").map(|v| v > 0.5).unwrap_or(false) || s.store.data.prefs.get("lang").map(|l| l == "vi").unwrap_or(false) {
                    "vi".into()
                } else {
                    "en".into()
                }
            });
        if let Some(mn) = s.store.data.prefs.get("mini_note") {
            ui.global::<Shell>().set_mini_note(mn.clone().into());
        }
        if (rot || smart_rot) && s.live {
            crate::ctl_rotate::apply(ui, rot);
        }
        let ab = pf("autobright").map(|v| v > 0.5).unwrap_or(false);
        sysg.set_auto_bright(ab);
        sysg.set_has_light(crate::system::has_light_sensor());
        if ab && s.live {
            crate::ctl_bright::apply(ui, true);
        }
        // media starts where the single volume was before 0.6.12
        sysg.set_media_volume(pf("media_volume").or(pf("volume")).unwrap_or(0.6));
        LIVE_AUDIO.with(|l| l.set(s.live));
        apply_volumes(&ui);
        if let Some(b) = pf("brightness") {
            sysg.set_brightness(b);
            if s.live {
                sys::set_brightness(b);
            }
        }
        let saved: Vec<(String, bool)> = ["dnd", "wifi", "bt", "dati", "airplane", "gps"]
            .iter()
            .filter_map(|t| s.store.data.prefs.get(&format!("t_{t}")).map(|v| (t.to_string(), v == "1")))
            .collect();
        sysg.set_charge_alert(pf("charge_alert").map(|v| v > 0.5).unwrap_or(true));
        sysg.set_guest_on(pf("guest_on").map(|v| v > 0.5).unwrap_or(false));
        sysg.set_nav_swap(pf("nav_swap").map(|v| v > 0.5).unwrap_or(false));
        let sd_default = pf("sd_default").map(|v| v > 0.5).unwrap_or(false);
        let sd_m = if sd_default { sys::sd_mount() } else { None };
        crate::camera::set_sd_dir(sd_m.clone());
        crate::files::set_downloads_base(sd_m.map(|m| m.join("Cheip")));
        let pins: Vec<String> = s.store.data.prefs.get("clip_pins").cloned().unwrap_or_default().lines().filter(|x| !x.trim().is_empty()).map(String::from).collect();
        PINS.with(|p| *p.borrow_mut() = pins.clone());
        let pin_list: Vec<slint::SharedString> = pins.iter().map(|s| s.as_str().into()).collect();
        ui.global::<Kbd>().set_pin_clips(model(pin_list));
        let live = s.live;
        drop(s);
        apply_kbd_lang(ui, &init_lang, false);
        if let Ok(mut s) = st.try_borrow_mut() {
            for (id, on) in &saved {
                if let Some(t) = s.toggles.iter_mut().find(|t| t.id == id.as_str()) {
                    t.on = *on;
                }
            }
            crate::radios::sync(&s);
            push_toggles(ui, &s);
        }
        if live {
            for (id, on) in saved {
                match id.as_str() {
                    "gps" if on => {
                        std::thread::spawn(|| {
                            // the modem comes up a while after the shell
                            for _ in 0..20 {
                                if crate::modem::set_location(true) {
                                    break;
                                }
                                std::thread::sleep(std::time::Duration::from_secs(15));
                            }
                        });
                    }
                    _ => {}
                }
            }
            // Sound output follows the Bluetooth headphones: they reconnect on
            // their own once trusted, so check every 15 s (bluetoothctl is cheap)
            std::thread::spawn(|| loop {
                sys::audio_route();
                std::thread::sleep(std::time::Duration::from_secs(15));
            });
        }
        let _ = size; // display size option removed: the default scale stays
    }
    crate::ctl_gadgets::wire(ui, &st);
    st
}

/// Total bytes received / sent on all interfaces except loopback
fn net_dev_bytes() -> (u64, u64) {
    let mut rx = 0u64;
    let mut tx = 0u64;
    let Ok(text) = std::fs::read_to_string("/proc/net/dev") else { return (0, 0) };
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else { continue };
        let name = iface.trim();
        if name == "lo" || name.is_empty() {
            continue;
        }
        let mut it = rest.split_whitespace();
        let r = it.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let _ = it.next();
        let t = it.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        rx = rx.saturating_add(r);
        tx = tx.saturating_add(t);
    }
    (rx, tx)
}

fn fmt_rate(bytes_per_sec: f64) -> String {
    let b = bytes_per_sec.max(0.0);
    if b >= 1048576.0 {
        format!("{:.1}M", b / 1048576.0)
    } else if b >= 1024.0 {
        format!("{:.0}K", b / 1024.0)
    } else {
        format!("{:.0}B", b)
    }
}

/// App Lock: (lock kind, app name) when this app must ask for the code first
fn applock_target(s: &State, id: &str) -> Option<(i32, String)> {
    let kind = crate::ctl_settings::lock_type(s);
    if kind == 0 {
        return None;
    }
    let list = s.store.data.prefs.get("applock").cloned().unwrap_or_default();
    if !list.split(',').any(|x| x == id) {
        return None;
    }
    let name = catalog().into_iter().find(|(a, _, _, _)| a == id).map(|(_, n, _, _)| n).unwrap_or_else(|| id.to_string());
    Some((kind, name))
}

/// Guest / Kids profile: end the session when its time limit is reached
fn guest_tick(ui: &AppWindow) {
    let Some(st) = shared() else { return };
    let ended = {
        let Ok(s) = st.try_borrow() else { return };
        let p = &s.store.data.prefs;
        if p.get("guest_on").map(|v| v != "1").unwrap_or(true) {
            return;
        }
        let limit: i64 = p.get("guest_limit").and_then(|v| v.parse().ok()).unwrap_or(0);
        if limit <= 0 {
            return;
        }
        let started: i64 = p.get("guest_started").and_then(|v| v.parse().ok()).unwrap_or(0);
        started > 0 && chrono::Local::now().timestamp() - started >= limit * 60
    };
    if !ended {
        return;
    }
    if let Ok(mut s) = st.try_borrow_mut() {
        s.store.data.prefs.insert("guest_on".into(), "0".into());
        s.store.data.prefs.remove("guest_started");
        s.store.save();
    }
    let sysg = ui.global::<Sys>();
    sysg.set_guest_on(false);
    let g = ui.global::<Shell>();
    if g.get_app_open() {
        g.invoke_close_app();
    }
    g.set_screen(ScreenId::Lock);
    crate::ctl_settings::refresh(ui);
    if let Ok(mut s) = st.try_borrow_mut() {
        post(ui, &mut s, "settings", "Guest session ended", "The time limit for the Guest / Kids profile was reached", crate::feedback::Sound::Notification);
    };
}

/// Scheduled restart / shutdown: fires once a day at the chosen HH:MM
fn sched_power_tick(ui: &AppWindow) {
    let Some(st) = shared() else { return };
    let now = Local::now();
    let today = now.format("%Y-%m-%d").to_string();
    let hhmm = now.format("%H:%M").to_string();
    let action = {
        let Ok(s) = st.try_borrow() else { return };
        let p = &s.store.data.prefs;
        let act = p.get("sched_power").cloned().unwrap_or_else(|| "off".into());
        if act != "restart" && act != "shutdown" {
            return;
        }
        let at = p.get("sched_time").cloned().unwrap_or_else(|| "03:00".into());
        if at != hhmm || p.get("sched_last").map(|d| *d == today).unwrap_or(false) {
            return;
        }
        act
    };
    if let Ok(mut s) = st.try_borrow_mut() {
        s.store.data.prefs.insert("sched_last".into(), today);
        s.store.save();
    }
    let what = if action == "restart" { "Restarting" } else { "Shutting down" };
    toast(ui, &format!("{what} now (scheduled)"));
    let arg = if action == "restart" { "reboot" } else { "off" };
    crate::bg(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = sys::helper(&["power", arg]);
    });
}

/// Timer di sistema: orologio ogni secondo, hardware ogni 5, modem in ctl_comm
pub fn start_timers(ui: &AppWindow, st: &Shared) -> Vec<slint::Timer> {
    let clock = slint::Timer::default();
    let w = ui.as_weak();
    let live_t = st.borrow().live;
    clock.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), move || {
        if let Some(ui) = w.upgrade() {
            // screen off: the clock once every 20 s (alarms and reminders
            // keep their own timers), nothing to draw in between
            thread_local! { static OFF_TICK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
            if ui.global::<Shell>().get_screen_off() && live_t {
                let n = OFF_TICK.with(|t| { let n = t.get().wrapping_add(1); t.set(n); n });
                if n % 20 != 0 {
                    return;
                }
            }
            if live_t {
                screen_timeout_tick(&ui);
                // SM-T295: follow the 3.5 mm jack so the codec switches between
                // the speaker (RX3 / SPK DAC) and headphone (HPHL/HPHR) paths
                sys::sm_t295_jack_tick();
                // Scheduled restart / shutdown at the chosen time
                sched_power_tick(&ui);
                // calendar reminders: twice a minute is on time and costs nothing
                thread_local! { static TICK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
                if TICK.with(|t| { let n = t.get().wrapping_add(1); t.set(n); n % 20 == 1 }) || ui.global::<Shell>().get_screen_off() {
                    calendar_reminders(&ui);
                }
            }
            push_clock(&ui, Local::now().naive_local());
            // Network speed indicator: /proc/net/dev is cheap and read only
            // while the screen is on and the option is enabled
            {
                thread_local! {
                    static NET_LAST: std::cell::Cell<Option<(u64, u64, std::time::Instant)>> = const { std::cell::Cell::new(None) };
                }
                let sys = ui.global::<Sys>();
                if live_t && sys.get_net_speed_on() && !ui.global::<Shell>().get_screen_off() {
                    let (rx, tx) = net_dev_bytes();
                    let now = std::time::Instant::now();
                    let text = NET_LAST.with(|n| {
                        let prev = n.get();
                        n.set(Some((rx, tx, now)));
                        match prev {
                            Some((prx, ptx, pt)) if rx >= prx && tx >= ptx => {
                                let dt = now.duration_since(pt).as_secs_f64().max(0.05);
                                Some(format!("↓{} ↑{}", fmt_rate((rx - prx) as f64 / dt), fmt_rate((tx - ptx) as f64 / dt)))
                            }
                            _ => None,
                        }
                    });
                    if let Some(t) = text {
                        sys.set_net_speed_text(t.into());
                    }
                } else if !sys.get_net_speed_text().is_empty() {
                    sys.set_net_speed_text("".into());
                    NET_LAST.with(|n| n.set(None));
                }
            }
            if ui.global::<Shell>().get_screen_off() && ui.global::<Shell>().get_aod_visible() {
                ui.global::<Shell>().set_aod_shift(((Local::now().minute() % 7) as i32) - 3);
            }
            // Sleep timer countdown (0 overhead when inactive)
            sleep_timer_tick(&ui);
            // StandBy Digital Photo Frame cycler (every 15s, ONLY while active in photo mode)
            if ui.global::<Shell>().get_standby_active() && ui.global::<Shell>().get_standby_has_photo() {
                thread_local! { static PHOTO_TICK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
                let pn = PHOTO_TICK.with(|t| { let n = t.get().wrapping_add(1); t.set(n); n });
                if pn % 15 == 0 {
                    standby_next_photo(&ui);
                }
            }
            // Night Light & Bedtime routine on their schedules: checked every 30 s
            thread_local! { static NL: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
            if NL.with(|t| { let n = t.get().wrapping_add(1); t.set(n); n % 30 == 1 }) {
                update_night(&ui);
                update_bedtime(&ui);
                guest_tick(&ui);
                crate::ctl_style::auto_tick(&ui);
            }
            // frame rate overlay: the renderer's own rolling measure (every 40
            // frames), honest about staleness, worst frame and dropped frames
            let sys = ui.global::<Sys>();
            let on = sys.get_show_fps();
            if on {
                let run = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).filter(|d| d.is_dir()).unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
                let r = std::fs::read_to_string(run.join("cheip-renderer.txt")).or_else(|_| std::fs::read_to_string("/run/cheip-renderer.txt")).unwrap_or_default();
                let renderer = if std::env::var("CHEIP_RENDERER").map(|v| v == "software").unwrap_or(false) {
                    "CPU".to_string()
                } else if r.starts_with("skia") {
                    "Skia".to_string()
                } else {
                    "FemtoVG".to_string()
                };
                let f = std::fs::read_to_string(run.join("cheip-frames.txt")).or_else(|_| std::fs::read_to_string("/run/cheip-frames.txt")).unwrap_or_default();
                let field = |key: &str| -> Option<&str> {
                    f.split(key).nth(1).and_then(|t| t.split(|c: char| c == ' ' || c == ',' || c == ';').next())
                };
                let interval: Option<f64> = field("interval ").and_then(|v| v.parse().ok());
                let cpu: Option<f64> = field("cpu ").and_then(|v| v.parse().ok());
                let worst: Option<f64> = field("worst ").and_then(|v| v.parse().ok());
                let fps: Option<f64> = field("fps ").and_then(|v| v.parse().ok());
                let dropped: Option<u32> = field("dropped ").and_then(|v| v.parse().ok());
                let total: Option<u32> = f.split(" of ").nth(1).and_then(|t| t.split(',').next()).and_then(|v| v.trim().parse().ok());
                let at: Option<u64> = f.split("at ").last().and_then(|t| t.trim().parse().ok());
                let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                let text = if f.trim().is_empty() {
                    format!("{renderer} · move something")
                } else {
                    match (fps, at) {
                        (Some(fps), Some(at)) if now_ms.saturating_sub(at) <= 2500 => format!(
                            "{} · {:.0} fps · cpu {:.0} ms · worst {:.0} ms · drop {}/{}",
                            renderer, fps, cpu.unwrap_or(0.0), worst.unwrap_or(0.0), dropped.unwrap_or(0), total.unwrap_or(0)
                        ),
                        (Some(_), Some(_)) => format!("{renderer} · idle"),
                        _ => match interval {
                            Some(ms) if ms > 0.0 => format!("{} · {:.0} fps · cpu {:.0} ms", renderer, 1000.0 / ms, cpu.unwrap_or(0.0)),
                            _ => format!("{renderer} · move something"),
                        },
                    }
                };
                sys.set_fps_text(text.into());
            }
        }
    });
    let hw = slint::Timer::default();
    let w = ui.as_weak();
    let live = st.borrow().live;
    if live { start_hw_thread(); }
    if live { hw.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(5), move || {
        if let Some(ui) = w.upgrade() {
            thread_local! { static HW_OFF: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
            if ui.global::<Shell>().get_screen_off() && HW_OFF.with(|t| { let n = t.get().wrapping_add(1); t.set(n); n % 6 != 0 }) {
                return;
            }
            push_hw(&ui);
        }
    }); }
    let plug = slint::Timer::default();
    if live {
        start_plug_watch();
        let w = ui.as_weak();
        plug.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(250), move || {
            if let Some(ui) = w.upgrade() {
                thread_local! { static PL_OFF: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
                if ui.global::<Shell>().get_screen_off() && PL_OFF.with(|t| { let n = t.get().wrapping_add(1); t.set(n); n % 4 != 0 }) {
                    return;
                }
                check_plug(&ui);
            }
        });
    }
    // OTA: look for an update 2 minutes after boot, then every 6 hours
    let ota = slint::Timer::default();
    if live {
        let w = ui.as_weak();
        let n = std::cell::Cell::new(0u32);
        ota.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(120), move || {
            let k = n.get();
            n.set(k + 1);
            if k % 180 == 0 {
                if let Some(ui) = w.upgrade() {
                    if !ui.global::<Sys>().get_update_ready() && ui.global::<Sys>().get_update_progress() < 0.0 {
                        check_update(&ui, true);
                    }
                }
            }
        });
    }
    // Radios: reconcile the hardware with the saved switches every 20 s.
    // NetworkManager, rfkill or a late modem probe can otherwise drift from
    // the shell's state (for example Wi-Fi coming back by itself). The worker
    // skips the check entirely when the hardware already matches.
    let radios = slint::Timer::default();
    if live {
        let w = ui.as_weak();
        let st = st.clone();
        radios.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(20), move || {
            if w.upgrade().is_none() { return; }
            if let Ok(s) = st.try_borrow() {
                if s.live { crate::radios::sync(&s); }
            }
        });
    }
    let mut v = vec![clock, hw, plug, ota, radios];
    v.extend(crate::ctl_comm::timers(ui, st));
    v.push(crate::ctl_files::timer(ui, st));
    #[cfg(feature = "native")]
    v.push(crate::ctl_sleep::timer(ui, st));
    v
}


thread_local! {
    static CLIPS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    static PINS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The newest text of the keyboard's clipboard
pub fn clip_latest() -> Option<String> {
    CLIPS.with(|c| c.borrow().first().cloned())
}

/// A text copied (Copy or Cut in a field): first in the keyboard's
/// clipboard, the same text only once, five at most
pub fn clip_copied(t: &str) {
    let t = t.trim_end_matches('\0').to_string();
    if t.trim().is_empty() {
        return;
    }
    let list = CLIPS.with(|c| {
        let mut c = c.borrow_mut();
        c.retain(|x| *x != t);
        c.insert(0, t);
        c.truncate(5);
        c.clone()
    });
    // the backend calls this from inside a key event: update after it
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui_handle() {
            let v: Vec<slint::SharedString> = list.iter().map(|s| s.as_str().into()).collect();
            ui.global::<Kbd>().set_clips(slint::ModelRc::new(slint::VecModel::from(v)));
        }
    });
}


// ---------- Multi-language keyboard controller ----------

fn kbd_enabled_list() -> Vec<String> {
    let raw = shared()
        .and_then(|st| st.try_borrow().ok().and_then(|s| s.store.data.prefs.get("kbd_langs").cloned()))
        .unwrap_or_else(|| "en,vi".into());
    let mut v: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty() && crate::telex::KBD_LANGS.iter().any(|s| s.code == *c))
        .map(String::from)
        .collect();
    if v.is_empty() {
        v.push("en".into());
        v.push("vi".into());
    }
    v
}

pub fn push_kbd_models(ui: &AppWindow) {
    let enabled = kbd_enabled_list();
    let cur = ui.global::<Kbd>().get_active_lang().to_string();
    let avail: Vec<crate::KbdLangItem> = crate::telex::KBD_LANGS
        .iter()
        .map(|s| crate::KbdLangItem {
            code: s.code.into(),
            name: s.name.into(),
            sub: s.sub.into(),
            short: s.short.into(),
            enabled: enabled.iter().any(|e| e == s.code),
            active: cur == s.code,
        })
        .collect();
    let active: Vec<crate::KbdLangItem> = avail.iter().filter(|x| x.enabled).cloned().collect();
    let g = ui.global::<Kbd>();
    g.set_avail_langs(model(avail));
    g.set_active_langs(model(active));
}

pub fn apply_kbd_lang(ui: &AppWindow, code: &str, notify: bool) {
    let spec = crate::telex::kbd_spec(code);
    let g = ui.global::<Kbd>();
    g.set_active_lang(spec.code.into());
    g.set_active_label(spec.name.into());
    g.set_active_short(spec.short.into());
    g.set_vi_mode(spec.code == "vi" || spec.code == "vi_vni");
    g.set_row1(model(spec.row1.iter().map(|s| SharedString::from(*s)).collect()));
    g.set_row2(model(spec.row2.iter().map(|s| SharedString::from(*s)).collect()));
    g.set_row3(model(spec.row3.iter().map(|s| SharedString::from(*s)).collect()));
    remember("kbd_active", spec.code.into());
    remember("kbd_vi", if spec.code == "vi" || spec.code == "vi_vni" { "1" } else { "0" }.into());
    push_kbd_models(ui);
    if notify {
        toast(ui, &format!("Keyboard: {}", spec.name));
    }
}

/// Smart auto-switch keyboard when the user changes system language in Settings.
pub fn sync_kbd_for_system_lang(ui: &AppWindow, sys_lang: &str) {
    if !ui.global::<Kbd>().get_smart_switch() {
        return;
    }
    let target = match sys_lang {
        "vi" => "vi",
        "fr" => "fr",
        "de" => "de",
        "es" => "es",
        "ru" => "ru",
        "ja" => "ja",
        "ko" => "ko",
        _ => "en",
    };
    let mut enabled = kbd_enabled_list();
    if !enabled.iter().any(|c| c == target) {
        enabled.push(target.to_string());
        remember("kbd_langs", enabled.join(","));
    }
    apply_kbd_lang(ui, target, false);
}

// ---------- SM-T295 super-tablet helpers (0 MB idle RAM) ----------

pub fn set_charge_limit(ui: &AppWindow, lim: i32) {
    let lim = match lim {
        80 => 80,
        85 => 85,
        _ => 0,
    };
    ui.global::<Sys>().set_charge_limit(lim);
    let mut live = false;
    if let Some(st) = shared() {
        if let Ok(mut s) = st.try_borrow_mut() {
            live = s.live;
            s.store.data.prefs.insert("charge_limit".into(), lim.to_string());
            s.store.save();
        }
    }
    if live {
        crate::bg(move || {
            let arg = match lim {
                80 => "80",
                85 => "85",
                _ => "off",
            };
            let _ = sys::helper(&["charge-limit", arg]);
        });
    }
    toast(
        ui,
        match lim {
            80 => "Battery protect: 80% max",
            85 => "Battery protect: 85% max",
            _ => "Battery protect off (100%)",
        },
    );
}

pub fn set_perf_profile(ui: &AppWindow, prof: i32) {
    let prof = prof.clamp(0, 2);
    ui.global::<Sys>().set_perf_profile(prof);
    let mut live = false;
    if let Some(st) = shared() {
        if let Ok(mut s) = st.try_borrow_mut() {
            live = s.live;
            s.store.data.prefs.insert("perf_profile".into(), prof.to_string());
            s.store.save();
            push_toggles(ui, &s);
        }
    }
    if live {
        crate::bg(move || {
            let arg = match prof {
                0 => "cool",
                2 => "performance",
                _ => "balanced",
            };
            let _ = sys::helper(&["profile", arg]);
        });
    }
    toast(
        ui,
        match prof {
            0 => "Profile: Cool (battery & low heat)",
            2 => "Profile: 60 FPS Performance",
            _ => "Profile: Balanced",
        },
    );
}

static SLEEP_TIMER_SECS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn set_sleep_timer(ui: &AppWindow, mins: i32) {
    let mins = mins.max(0);
    SLEEP_TIMER_SECS.store(mins as u64 * 60, std::sync::atomic::Ordering::Relaxed);
    ui.global::<Sys>().set_sleep_timer_min(mins);
    if let Some(st) = shared() {
        if let Ok(s) = st.try_borrow() {
            push_toggles(ui, &s);
        }
    }
    if mins == 0 {
        toast(ui, "Sleep timer off");
    } else {
        toast(ui, &format!("Sleep timer: {mins} min"));
    }
}

fn sleep_timer_tick(ui: &AppWindow) {
    let rem = SLEEP_TIMER_SECS.load(std::sync::atomic::Ordering::Relaxed);
    if rem == 0 {
        return;
    }
    let next = rem - 1;
    SLEEP_TIMER_SECS.store(next, std::sync::atomic::Ordering::Relaxed);
    let mins_left = ((next + 59) / 60) as i32;
    let sysg = ui.global::<Sys>();
    if sysg.get_sleep_timer_min() != mins_left {
        sysg.set_sleep_timer_min(mins_left);
        if let Some(st) = shared() {
            if let Ok(s) = st.try_borrow() {
                push_toggles(ui, &s);
            }
        }
    }
    if next == 0 {
        ui.global::<crate::Audio>().invoke_stop();
        ui.global::<Files>().invoke_stop_audio();
        sysg.set_caffeine(false);
        toast(ui, "Sleep timer finished");
        if !ui.global::<Shell>().get_screen_off() {
            on_key(crate::keys::Key::Power);
        }
    }
}

pub fn clean_ram(ui: &AppWindow) {
    let (live, has_android_open) = shared()
        .and_then(|st| st.try_borrow().ok().map(|s| (s.live, s.recents.iter().any(|r| r.android))))
        .unwrap_or((false, false));
    toast(ui, "Cleaning RAM & cooling down…");
    if !live {
        return;
    }
    crate::bg(move || {
        let out = if has_android_open {
            sys::helper_out(&["clean-ram"])
        } else {
            sys::helper_out(&["clean-ram", "stop-android"])
        };
        let (used, total) = sys::memory();
        set_hw_mem(used, total);
        let msg = if let Some(line) = out {
            let mut freed = 0i32;
            let mut avail = 0i32;
            let mut temp = 0i32;
            for tok in line.split_whitespace() {
                if let Some(v) = tok.strip_prefix("freed=") {
                    freed = v.parse().unwrap_or(0);
                } else if let Some(v) = tok.strip_prefix("avail=") {
                    avail = v.parse().unwrap_or(0);
                } else if let Some(v) = tok.strip_prefix("temp=") {
                    temp = v.parse().unwrap_or(0);
                }
            }
            if temp > 0 {
                format!("Cleaned +{freed} MB · {avail} MB free · {temp}°C")
            } else {
                format!("Cleaned +{freed} MB · {avail} MB free")
            }
        } else {
            format!("RAM cleaned · {} MB used", used)
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_handle() {
                push_hw(&ui);
                toast(&ui, &msg);
            }
        });
    });
}

pub fn toggle_reading_mode(ui: &AppWindow) {
    let on = !ui.global::<Sys>().get_reading_mode();
    ui.global::<Sys>().set_reading_mode(on);
    if let Some(st) = shared() {
        if let Ok(mut s) = st.try_borrow_mut() {
            if on {
                if s.store.data.style.scheme != 4 {
                    let prev = s.store.data.style.scheme.to_string();
                    s.store.data.prefs.insert("prev_scheme".into(), prev);
                }
                s.store.data.style.scheme = 4;
            } else {
                let prev = s
                    .store
                    .data
                    .prefs
                    .get("prev_scheme")
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(0);
                s.store.data.style.scheme = prev;
            }
            s.store.save();
            crate::ctl_style::apply_from(ui, &s);
            push_toggles(ui, &s);
        }
    }
    toast(ui, if on { "Reading mode ON (Grayscale)" } else { "Reading mode OFF" });
}

thread_local! {
    static EREADER_PREV: std::cell::Cell<(bool, bool, bool)> = const { std::cell::Cell::new((false, false, false)) };
    static STANDBY_PREV_BRIGHT: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
    static STANDBY_PHOTOS: RefCell<Vec<std::path::PathBuf>> = const { RefCell::new(Vec::new()) };
    static STANDBY_IDX: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BEDTIME_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BEDTIME_PREV: std::cell::Cell<(f32, i32)> = const { std::cell::Cell::new((0.55, 1)) };
}

pub fn toggle_ereader(ui: &AppWindow) {
    let sysg = ui.global::<Sys>();
    let on = !sysg.get_ereader_mode();
    sysg.set_ereader_mode(on);
    if on {
        let was_reading = sysg.get_reading_mode();
        let was_caffeine = sysg.get_caffeine();
        let was_rot = sysg.get_auto_rotate();
        EREADER_PREV.with(|p| p.set((was_reading, was_caffeine, was_rot)));
        if !was_reading {
            toggle_reading_mode(ui);
        }
        sysg.set_caffeine(true);
        crate::ctl_rotate::lock_current(ui);
        toast(ui, "E-Reader ON · Grayscale + Caffeine + Vol keys scroll");
    } else {
        let (was_reading, was_caffeine, was_rot) = EREADER_PREV.with(|p| p.get());
        if !was_reading && sysg.get_reading_mode() {
            toggle_reading_mode(ui);
        }
        sysg.set_caffeine(was_caffeine);
        sysg.set_auto_rotate(was_rot);
        if was_rot {
            crate::ctl_rotate::clear_manual();
        }
        crate::ctl_rotate::apply(ui, was_rot);
        toast(ui, "E-Reader mode OFF");
    }
    if let Some(st) = shared() {
        if let Ok(s) = st.try_borrow() {
            push_toggles(ui, &s);
        }
    }
}

fn scan_standby_photos() -> Vec<std::path::PathBuf> {
    let home = crate::files::home();
    let dirs = [home.join("Pictures"), home.join("DCIM"), home.join("Pictures/Screenshots")];
    let mut out = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() {
                continue;
            }
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
                out.push(p);
                if out.len() >= 64 {
                    break;
                }
            }
        }
        if out.len() >= 64 {
            break;
        }
    }
    out.sort();
    out
}

pub fn enter_standby(ui: &AppWindow, photos: bool) {
    let sh = ui.global::<Shell>();
    sh.set_controls_open(false);
    let already = sh.get_standby_active();
    if !already {
        let cur = ui.global::<Sys>().get_brightness();
        STANDBY_PREV_BRIGHT.with(|b| b.set(Some(cur)));
        let dim = cur.min(0.18).max(0.05);
        ui.global::<Sys>().set_brightness(dim);
        let live = shared().and_then(|st| st.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
        if live {
            sys_set_brightness(dim);
        }
        sh.set_standby_active(true);
    }
    if photos {
        let list = scan_standby_photos();
        if list.is_empty() {
            STANDBY_PHOTOS.with(|p| p.borrow_mut().clear());
            sh.set_standby_has_photo(false);
            sh.set_standby_photo_empty(true);
            sh.set_standby_photo(slint::Image::default());
            toast(ui, "StandBy clock · Add photos to ~/Pictures for Photo Frame");
        } else {
            STANDBY_PHOTOS.with(|p| *p.borrow_mut() = list);
            STANDBY_IDX.with(|i| i.set(0));
            sh.set_standby_photo_empty(false);
            sh.set_standby_has_photo(true);
            standby_next_photo(ui);
        }
    } else {
        STANDBY_PHOTOS.with(|p| p.borrow_mut().clear());
        sh.set_standby_has_photo(false);
        sh.set_standby_photo_empty(false);
        sh.set_standby_photo(slint::Image::default());
    }
}

pub fn exit_standby(ui: &AppWindow) {
    let sh = ui.global::<Shell>();
    if !sh.get_standby_active() {
        return;
    }
    sh.set_standby_active(false);
    sh.set_standby_has_photo(false);
    sh.set_standby_photo_empty(false);
    sh.set_standby_photo(slint::Image::default());
    STANDBY_PHOTOS.with(|p| p.borrow_mut().clear());
    if let Some(prev) = STANDBY_PREV_BRIGHT.with(|b| b.take()) {
        ui.global::<Sys>().set_brightness(prev);
        let live = shared().and_then(|st| st.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
        if live {
            sys_set_brightness(prev);
        }
    }
    crate::keys::LAST_ACTIVITY.store(crate::keys::mono_secs(), std::sync::atomic::Ordering::Relaxed);
}

fn standby_next_photo(ui: &AppWindow) {
    let path = STANDBY_PHOTOS.with(|list| {
        let list = list.borrow();
        if list.is_empty() {
            return None;
        }
        let idx = STANDBY_IDX.with(|i| {
            let cur = i.get() % list.len();
            i.set((cur + 1) % list.len());
            cur
        });
        list.get(idx).cloned()
    });
    let Some(path) = path else {
        ui.global::<Shell>().set_standby_has_photo(false);
        return;
    };
    let w = ui.as_weak();
    crate::bg(move || {
        let Ok(img) = image::open(&path) else { return };
        let thumb = img.thumbnail(800, 500).to_rgba8();
        let (pw, ph) = thumb.dimensions();
        let raw = thumb.into_raw();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = w.upgrade() else { return };
            let sh = ui.global::<Shell>();
            if !sh.get_standby_active() {
                return;
            }
            let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&raw, pw, ph);
            sh.set_standby_photo(slint::Image::from_rgba8(buf));
            sh.set_standby_has_photo(true);
        });
    });
}

pub fn update_bedtime(ui: &AppWindow) {
    let sysg = ui.global::<Sys>();
    let enabled = sysg.get_bedtime_on();
    let now = Local::now();
    let mins = now.hour() as i32 * 60 + now.minute() as i32;
    let want = enabled && crate::night::inside(mins, 23 * 60, 7 * 60);
    let was = BEDTIME_ACTIVE.with(|b| b.get());
    let live = shared().and_then(|st| st.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
    if want && !was {
        BEDTIME_ACTIVE.with(|b| b.set(true));
        let cur_b = sysg.get_brightness();
        let cur_p = sysg.get_perf_profile();
        BEDTIME_PREV.with(|p| p.set((cur_b, cur_p)));
        let dim = cur_b.min(0.22).max(0.08);
        sysg.set_brightness(dim);
        if live {
            sys_set_brightness(dim);
        }
        if cur_p != 0 {
            sysg.set_perf_profile(0);
            if live {
                crate::bg(|| {
                    let _ = sys::helper(&["profile", "cool"]);
                });
            }
        }
        if sysg.get_night_alpha() < 0.08 {
            sysg.set_night_alpha(0.09);
        }
    } else if !want && was {
        BEDTIME_ACTIVE.with(|b| b.set(false));
        let (prev_b, prev_p) = BEDTIME_PREV.with(|p| p.get());
        sysg.set_brightness(prev_b);
        if live {
            sys_set_brightness(prev_b);
        }
        if sysg.get_perf_profile() != prev_p {
            sysg.set_perf_profile(prev_p);
            if live {
                let arg = match prev_p {
                    0 => "cool",
                    2 => "performance",
                    _ => "balanced",
                };
                crate::bg(move || {
                    let _ = sys::helper(&["profile", arg]);
                });
            }
        }
        update_night(ui);
    } else if want && sysg.get_night_alpha() < 0.08 {
        sysg.set_night_alpha(0.09);
    }
}

/// Screen Torch fallback for devices without rear camera flash LED (e.g. SM-T295).
/// Raises display brightness to 100%, shows pure-white/warm overlay, and restores
/// the exact previous brightness when turned off.
fn set_screen_torch(ui: &AppWindow, on: bool) {
    thread_local! {
        static SAVED_BL: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
    }
    let sh = ui.global::<Shell>();
    let sysg = ui.global::<Sys>();
    let marker = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"))
        .join("cheip-torch-on");
    let live = shared().and_then(|st| st.try_borrow().ok().map(|s| s.live)).unwrap_or(false);
    if on {
        if !sh.get_screen_torch() {
            SAVED_BL.with(|c| c.set(Some(sysg.get_brightness())));
        }
        sh.set_controls_open(false);
        sh.set_screen_torch(true);
        sysg.set_brightness(1.0);
        if live {
            sys::set_brightness(1.0);
            let _ = std::fs::write(&marker, b"1");
        }
        crate::keys::touch_activity();
    } else {
        sh.set_screen_torch(false);
        if live {
            let _ = std::fs::remove_file(&marker);
        }
        if let Some(prev) = SAVED_BL.with(|c| c.take()) {
            sysg.set_brightness(prev);
            if live {
                sys::set_brightness(prev);
            }
        }
    }
    if let Some(st) = shared() {
        if let Ok(mut s) = st.try_borrow_mut() {
            if let Some(t) = s.toggles.iter_mut().find(|t| t.id == "torcia") {
                t.on = on;
            }
            push_toggles(ui, &s);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct DoubleTapState {
    off: bool,
    last_tap_ms: u64,
    last_x: f32,
    last_y: f32,
    last_toggle_ms: u64,
}

impl DoubleTapState {
    const fn new() -> Self {
        Self { off: false, last_tap_ms: 0, last_x: 0.0, last_y: 0.0, last_toggle_ms: 0 }
    }

    fn tap(&mut self, now_ms: u64, x: f32, y: f32) -> bool {
        if self.last_toggle_ms > 0 && now_ms.saturating_sub(self.last_toggle_ms) < 750 {
            return false;
        }
        let gap = now_ms.saturating_sub(self.last_tap_ms);
        let dx = x - self.last_x;
        let dy = y - self.last_y;
        let near = (dx * dx + dy * dy) <= (40.0 * 40.0);
        if self.last_tap_ms > 0 && gap < 60 && near {
            // Contact bounce of the same tap
            return false;
        }
        if self.last_tap_ms > 0 && (60..=390).contains(&gap) && near {
            self.last_tap_ms = 0;
            self.last_toggle_ms = now_ms;
            true
        } else {
            self.last_tap_ms = now_ms;
            self.last_x = x;
            self.last_y = y;
            false
        }
    }
}

#[cfg(test)]
mod double_tap_tests {
    use super::DoubleTapState;

    #[test]
    fn valid_double_tap_fires_and_enforces_cooldown() {
        let mut dt = DoubleTapState::new();
        assert!(!dt.tap(1000, 120.0, 200.0));
        assert!(dt.tap(1220, 130.0, 210.0));
        // Inside 700ms cooldown
        assert!(!dt.tap(1400, 130.0, 210.0));
        assert!(!dt.tap(1600, 130.0, 210.0));
        // After cooldown, a fresh double-tap fires again
        assert!(!dt.tap(2000, 130.0, 210.0));
        assert!(dt.tap(2250, 140.0, 205.0));
    }

    #[test]
    fn bounce_and_far_and_slow_taps_do_not_false_trigger() {
        let mut dt = DoubleTapState::new();
        assert!(!dt.tap(1000, 100.0, 100.0));
        // Bounce (< 40ms) is ignored, real 2nd tap still fires
        assert!(!dt.tap(1015, 101.0, 100.0));
        assert!(dt.tap(1180, 105.0, 102.0));

        // Too far apart (> 60px) starts a new pair
        let mut dt2 = DoubleTapState::new();
        assert!(!dt2.tap(1000, 50.0, 50.0));
        assert!(!dt2.tap(1150, 200.0, 50.0));
        assert!(dt2.tap(1350, 210.0, 55.0));

        // Too slow (> 450ms) starts a new pair
        let mut dt3 = DoubleTapState::new();
        assert!(!dt3.tap(1000, 50.0, 50.0));
        assert!(!dt3.tap(1600, 50.0, 50.0));
        assert!(dt3.tap(1850, 55.0, 52.0));
    }
}
