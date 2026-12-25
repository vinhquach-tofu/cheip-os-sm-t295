//! Impostazioni: pagine Wi-Fi, Bluetooth, rete mobile, archiviazione, ecc.

use crate::controller::{catalog, glyph, model, shared, toast, Shared, State};
use crate::system as sys;
use crate::with;
use crate::*;
use slint::{ComponentHandle, SharedString};

fn wifi_rows(v: Vec<(sys::WifiNet, crate::wifi::Profile)>) -> Vec<WifiRow> {
    v.into_iter().map(|(n,p)| WifiRow {
        ssid: n.ssid.into(), signal: n.signal, secure: n.secure, active: n.active,
        uuid: p.id.into(), auto_join: p.auto, manual: p.manual, address: p.address.into(),
        gateway: p.gateway.into(), dns: p.dns.into(), mac: p.mac.into(), band: p.band.into(),
        proxy: p.proxy.into(), personal: p.security == "wpa-psk",
    }).collect()
}

pub fn hide_wifi_private(ui: &AppWindow) {
    let s = ui.global::<Settings>();
    s.set_wifi_qr(Default::default());
    s.set_qr_visible(false);
    s.set_wifi_password("".into());
    s.set_wifi_prompt("".into());
}

fn scan(ui: &AppWindow, msg: Option<String>) {
    let s = ui.global::<Settings>();
    if !ui.global::<Sys>().get_wifi_on() || s.get_wifi_busy() { return; }
    s.set_wifi_busy(true);
    s.set_wifi_msg(msg.clone().unwrap_or_default().into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // just switched on, the radio needs a few seconds before it sees
        // anything: the wheel keeps turning while it tries again
        let mut nets = sys::wifi_scan();
        if nets.is_empty() {
            for _ in 0..3 {
                if crate::radios::blocked() { break; }
                std::thread::sleep(std::time::Duration::from_secs(3));
                nets = sys::wifi_scan();
                if !nets.is_empty() {
                    break;
                }
            }
        } else if nets.len() == 1 && sys::wifi_connected() {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let more = sys::wifi_scan();
            if more.len() >= nets.len() {
                nets = more;
            }
        }
        let count = nets.len();
        let nets = crate::wifi::merge(nets, crate::wifi::profiles());
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            let s = ui.global::<Settings>();
            s.set_wifi_busy(false);
            let label = msg.unwrap_or_else(|| if count == 0 { "No networks found".into() } else { format!("{count} networks") });
            s.set_wifi_msg(label.into());
            s.set_networks(model(wifi_rows(nets)));
        });
    });
}

/// Reti finte per screenshot e test
pub fn demo_networks(ui: &AppWindow, nets: Vec<sys::WifiNet>) {
    let s = ui.global::<Settings>();
    s.set_wifi_msg(format!("{} networks", nets.len()).into());
    s.set_networks(model(wifi_rows(crate::wifi::merge(nets, Vec::new()))));
}

// ---------- Pagine generiche ----------

thread_local! {
    static STACK: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    static ERASE_ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BUILD_TAPS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static WIN_ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BT: std::cell::RefCell<Vec<sys::BtDev>> = const { std::cell::RefCell::new(Vec::new()) };
    static BT_SCANNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BT_FORGET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BT_BUSY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static BT_TICK: std::cell::RefCell<Option<slint::Timer>> = const { std::cell::RefCell::new(None) };
    static PIN_OLD: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static PROCS: std::cell::RefCell<Vec<(i32, String, u64, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
    static PROCS_BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PRINTERS: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    static JOBS: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    static CUPS_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DISCOVERED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    static PRINT_BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static MOBILE: std::cell::RefCell<Option<MobileInfo>> = const { std::cell::RefCell::new(None) };
    static MOBILE_MODES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    static MOBILE_NETS: std::cell::RefCell<Vec<crate::modem::Network>> = const { std::cell::RefCell::new(Vec::new()) };
    static MOBILE_BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SOUND_FILES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    // 0 = not loaded, 1 = loading, 2 = loaded
    static SOUNDS_LOADED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Debug, Default)]
struct MobileInfo {
    details: crate::modem::Details,
    modes: Vec<String>,
    roaming: bool,
    apn: crate::radios::Apn,
    rx: u64,
    tx: u64,
}

/// 20 s scan; the list refreshes every 3 s while it runs
fn bt_scan(ui: &AppWindow) {
    let weak = ui.as_weak();
    let tick = slint::Timer::default();
    tick.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(3), move || {
        if let Some(ui) = weak.upgrade() {
            bt_job(&ui, || None);
        }
    });
    BT_TICK.with(|t| *t.borrow_mut() = Some(tick));
    ui.global::<Settings>().set_busy_key("act:btscan".into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        sys::bt_scan(20);
        let _ = slint::invoke_from_event_loop(move || {
            BT_TICK.with(|t| *t.borrow_mut() = None);
            BT_SCANNING.with(|b| b.set(false));
            if let Some(ui) = weak.upgrade() {
                if ui.global::<Settings>().get_busy_key() == "act:btscan" {
                    ui.global::<Settings>().set_busy_key("".into());
                }
                bt_job(&ui, || None);
            }
        });
    });
}

/// Runs a Bluetooth job off the UI thread, then reloads the device list and
/// the page; `msg` is shown as a toast when the job returns one
fn bt_job(ui: &AppWindow, job: impl FnOnce() -> Option<String> + Send + 'static) {
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let msg = job();
        let devs = sys::bt_devices();
        let _ = slint::invoke_from_event_loop(move || {
            BT.with(|b| *b.borrow_mut() = devs);
            let Some(ui) = weak.upgrade() else { return };
            // a pairing or connection ends with its message; the list
            // refreshes of a scan don't stop its wheel
            if let Some(m) = msg {
                BT_BUSY.with(|b| *b.borrow_mut() = None);
                if ui.global::<Settings>().get_busy_key().starts_with("bt:") {
                    ui.global::<Settings>().set_busy_key("".into());
                }
                toast(&ui, &m);
            }
            refresh(&ui);
        });
    });
}

fn bt_tap(ui: &AppWindow, mac: &str) {
    if BT_BUSY.with(|b| b.borrow().is_some()) {
        return;
    }
    let Some(d) = BT.with(|b| b.borrow().iter().find(|d| d.mac == mac).cloned()) else { return };
    let mac = mac.to_string();
    if BT_FORGET.with(|f| f.get()) && d.paired {
        BT_FORGET.with(|f| f.set(false));
        let name = d.name.clone();
        bt_job(ui, move || {
            sys::bt_forget(&mac);
            Some(format!("{name} forgotten"))
        });
        return;
    }
    BT_BUSY.with(|b| *b.borrow_mut() = Some(mac.clone()));
    ui.global::<Settings>().set_busy_key(format!("bt:{mac}").into());
    refresh(ui);
    let name = d.name.clone();
    bt_job(ui, move || {
        if d.connected {
            sys::bt_disconnect(&mac);
            Some(format!("{name} disconnected"))
        } else {
            let r = if d.paired { sys::bt_connect(&mac) } else { sys::bt_pair(&mac) };
            Some(match r {
                Ok(()) => format!("Connected to {name}"),
                Err(e) => e,
            })
        }
    });
}

/// Pagine disegnate a mano nello .slint
const CUSTOM: [&str; 12] = ["wifi", "wifi-profile", "sound", "battery", "storage", "android", "update", "appinfo", "style", "display", "keyboard", "aod"];

fn row(kind: i32, key: &str, title: &str, sub: &str, glyph: SharedString, on: bool, value: f32) -> SRow {
    SRow { kind, key: key.into(), title: crate::i18n::tr(title).into(), subtitle: crate::i18n::tr(sub).into(), glyph, on, value }
}
fn h(t: &str) -> SRow {
    row(0, "", t, "", "".into(), false, 0.0)
}
fn nav(k: &str, t: &str, sub: &str, g: SharedString) -> SRow {
    row(1, k, t, sub, g, false, 0.0)
}
fn sw(k: &str, t: &str, sub: &str, on: bool) -> SRow {
    row(2, k, t, sub, "".into(), on, 0.0)
}
/// CPU top speeds (kHz, label) for the Settings slider; read at boot from /var/lib/cheip/perf
const CPU_STEPS: [(u32, &str); 4] = [(787200, "787 MHz"), (998400, "998 MHz"), (1094400, "1.09 GHz"), (1190400, "1.19 GHz")];

fn khz_list(f: &str) -> Vec<u32> {
    std::fs::read_to_string(format!("/sys/devices/system/cpu/cpu0/cpufreq/{f}")).unwrap_or_default().split_whitespace().filter_map(|v| v.parse().ok()).collect()
}

/// Overclock offered: the device tree has turbo steps and boost can be set
fn oc_available() -> bool {
    std::path::Path::new("/sys/devices/system/cpu/cpufreq/boost").exists() && !khz_list("scaling_boost_frequencies").is_empty()
}

fn oc_on(st: &State) -> bool {
    pb(st, "overclock", false)
}

/// CPU top speeds on the slider, read from the processor of this phone
/// (every SoC its own list); the turbo steps join when overclock is on
fn cpu_steps(st: &State) -> Vec<u32> {
    let mut v: Vec<u32> = khz_list("scaling_available_frequencies").into_iter().filter(|k| *k >= 600000).collect();
    if v.is_empty() {
        v = CPU_STEPS.iter().map(|(k, _)| *k).collect();
    }
    if oc_on(st) {
        v.extend(khz_list("scaling_boost_frequencies"));
    }
    v.sort();
    v.dedup();
    v
}

fn khz_label(k: u32) -> String {
    if k >= 1_000_000 { format!("{:.2} GHz", k as f32 / 1_000_000.0) } else { format!("{} MHz", k / 1000) }
}

/// Refresh rate of the screen (Hz): the current display mode, 60 off the phone
fn panel_hz() -> u32 {
    #[cfg(feature = "device")]
    return i_slint_backend_linuxkms::panel_refresh_hz();
    #[cfg(not(feature = "device"))]
    60
}

/// Frame rates offered in Settings > Display: 0 (Dynamic) first, then 30,
/// 60, 90 and 120 up to what the panel does (and the panel's own rate)
fn fps_options() -> Vec<u32> {
    let panel = panel_hz();
    let mut v: Vec<u32> = [30, 60, 90, 120].into_iter().filter(|f| *f <= panel).collect();
    if panel > 30 && !v.contains(&panel) {
        v.push(panel);
    }
    v.insert(0, 0);
    v
}

/// The saved frame rate (0 = Dynamic), never above the panel. Default: the
/// panel's own rate; Dynamic is opt-in until it is measured on the phones
fn fps_pref(st: &State) -> u32 {
    let f = st.store.data.prefs.get("frame_rate").and_then(|v| v.parse::<u32>().ok()).unwrap_or(panel_hz());
    if f == 0 { 0 } else { f.min(panel_hz()).max(30) }
}

/// Frame rate rows on the Display page, and the cap in the renderer
pub fn apply_frame_rate(ui: &AppWindow, st: &State) {
    let panel = panel_hz();
    let opts = fps_options();
    let cur = fps_pref(st);
    let labels: Vec<SharedString> = opts.iter().map(|f| if *f == 0 {
        format!("Dynamic ({} to {} fps)", 30.min(panel), panel).into()
    } else {
        format!("{f} fps").into()
    }).collect();
    let g = ui.global::<Settings>();
    g.set_fps_choices(model(labels));
    g.set_fps_cur(opts.iter().position(|f| *f == cur).unwrap_or(0) as i32);
    #[cfg(feature = "device")]
    i_slint_backend_linuxkms::set_frame_rate(cur);
}

/// The graphics clock at its top step now (MHz), from devfreq or kgsl
fn gpu_max_label() -> String {
    let rd = |p: &str| std::fs::read_to_string(p).ok().and_then(|v| v.trim().parse::<u64>().ok());
    let mut hz = None;
    if let Ok(dir) = std::fs::read_dir("/sys/class/devfreq") {
        for d in dir.flatten() {
            let p = d.path();
            let name = std::fs::read_to_string(p.join("name")).unwrap_or_default();
            let tag = format!("{name}{}", p.display()).to_lowercase();
            if tag.contains("gpu") || tag.contains("kgsl") || tag.contains("adreno") {
                hz = rd(&p.join("max_freq").to_string_lossy());
                break;
            }
        }
    }
    if hz.is_none() {
        hz = rd("/sys/class/kgsl/kgsl-3d0/max_gpuclk");
    }
    match hz {
        Some(h) if h > 0 => format!("graphics top now {} MHz", h / 1_000_000),
        _ => "graphics top speed not reported".into(),
    }
}

/// The processor's sleep states deeper than the plain wait (state0): their
/// names, empty when the kernel of this phone has none
fn idle_states() -> Vec<String> {
    let mut v: Vec<(String, String)> = std::fs::read_dir("/sys/devices/system/cpu/cpu0/cpuidle").map(|it| it.flatten()
        .filter_map(|d| {
            let n = d.file_name().to_string_lossy().to_string();
            (n.starts_with("state") && n != "state0").then(|| (n, std::fs::read_to_string(d.path().join("name")).unwrap_or_default().trim().to_string()))
        }).collect()).unwrap_or_default();
    v.sort();
    v.into_iter().map(|(_, name)| name).filter(|n| !n.is_empty()).take(4).collect()
}

/// Graphics overclock offered: the device tree the helper patches is there
fn gpu_oc_available() -> bool {
    ["qcom-msm8926-microsoft-superman-lte.dtb", "qcom-msm8926-microsoft-tesla.dtb", "qcom-msm8226-microsoft-dempsey.dtb", "qcom-msm8226-microsoft-makepeace.dtb"]
        .iter()
        .any(|d| std::path::Path::new("/boot").join(d).exists())
}

/// Graphics overclock armed: the helper's flag (live), the pref (demo)
fn gpu_oc_on(st: &State) -> bool {
    if st.live { std::path::Path::new("/var/lib/cheip/oc-gpu").exists() } else { pb(st, "gpu_oc", false) }
}

/// The chosen top speed (kHz): the saved one, else the top normal step
fn cpu_khz(st: &State, steps: &[u32]) -> u32 {
    let saved = st.store.data.prefs.get("cpu_khz").and_then(|v| v.parse::<u32>().ok())
        .or_else(|| st.store.data.prefs.get("cpu").and_then(|v| v.parse::<usize>().ok()).map(|i| CPU_STEPS[i.min(3)].0));
    let normal_top = khz_list("scaling_available_frequencies").into_iter().max().unwrap_or(1190400);
    let want = saved.unwrap_or(normal_top);
    *steps.iter().min_by_key(|k| (**k as i64 - want as i64).abs()).unwrap_or(&want)
}

fn val(k: &str, t: &str, sub: &str) -> SRow {
    row(3, k, t, sub, "".into(), false, 0.0)
}
/// RAM swap sizes on the slider, in MB: off, then a quarter, half, three
/// quarters and all of this device's memory (rounded up to a whole GB, so
/// the Lumia's 738 MB keeps 256, 512, 768 MB and 1 GB; a 6 GB phone gets
/// 1.5, 3, 4.5 and 6 GB). All compressed in memory. No swap file any more:
/// on the microSD it made the phone stall for minutes
fn zram_steps() -> [u32; 5] {
    static BASE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let base = *BASE.get_or_init(|| {
        let mb = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| t.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1).and_then(|k| k.parse::<u32>().ok())))
            .map(|kb| kb / 1024)
            .unwrap_or(1024);
        (mb.div_ceil(1024) * 1024).clamp(1024, 8192)
    });
    [0, base / 4, base / 2, base * 3 / 4, base]
}

fn mb_label(mb: u32) -> String {
    match mb {
        0 => "Off".into(),
        m if m < 1024 => format!("{m} MB"),
        m if m % 1024 == 0 => format!("{} GB", m / 1024),
        m => format!("{:.1} GB", m as f32 / 1024.0),
    }
}

/// The swap size a device starts with: half its memory, 1 GB at least, 4 GB
/// at most (the same sum as the service does at boot)
fn zram_default_mb() -> u32 {
    let base = zram_steps()[4];
    (base / 2).clamp(1024, 4096)
}

fn zram_step(st: &State) -> usize {
    let steps = zram_steps();
    // chosen on the slider: kept as its label ("1 GB"; 2 to 4 GB from 0.6.26,
    // with the swap file, are the top step now)
    if let Some(cur) = st.store.data.prefs.get("zram") {
        return steps.iter().position(|m| mb_label(*m) == *cur).unwrap_or(if cur == "Off" { 0 } else { 4 });
    }
    // never touched: what the system uses
    let mb = std::fs::read_to_string("/var/lib/cheip/zram").ok().and_then(|t| t.trim().parse::<u32>().ok()).unwrap_or_else(zram_default_mb);
    (0..5).min_by_key(|&i| (steps[i] as i64 - mb as i64).abs()).unwrap_or(4)
}
thread_local! { static ZRAM_GEN: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }

fn sl(k: &str, t: &str, v: f32) -> SRow {
    row(4, k, t, "", "".into(), false, v)
}
fn radio(k: &str, t: &str, on: bool) -> SRow {
    row(5, k, t, "", "".into(), on, 0.0)
}
fn act(k: &str, t: &str, sub: &str, g: SharedString) -> SRow {
    row(6, k, t, sub, g, false, 0.0)
}
fn danger(k: &str, t: &str, sub: &str) -> SRow {
    row(7, k, t, sub, "".into(), false, 0.0)
}
/// A feature this device can't do yet: shown, switched off, the reason under it
fn off(t: &str, reason: &str) -> SRow {
    row(9, "", t, reason, "".into(), false, 0.0)
}
/// The same, with a key of its own: two disabled rows with one title must not collide
fn offk(k: &str, t: &str, reason: &str) -> SRow {
    row(9, k, t, reason, "".into(), false, 0.0)
}
/// Settings > About, at the bottom: everyone helping on GitHub (ports,
/// apps, translations, testing). Names are not translated
fn credit_rows() -> Vec<SRow> {
    let people = crate::credits::people();
    if people.is_empty() {
        return vec![];
    }
    let mut v = vec![h("Credits"), note("Cheip OS is made with people who port it to their phones, build apps, translate and test. Thank you!")];
    for p in people {
        v.push(SRow { kind: 3, key: "".into(), title: p.who.into(), subtitle: p.did.into(), glyph: "".into(), on: false, value: 0.0 });
    }
    v
}
fn note(t: &str) -> SRow {
    row(8, "", t, "", "".into(), false, 0.0)
}

/// Valori a scelta: la riga mostra il valore e un tocco passa al successivo
// (no lists without a row: Performance, USB mode, Private DNS, animation
// scale and the old screen timeout list did nothing and are gone)
const OPTIONS: [(&str, &[&str]); 25] = [
    ("zram", &["512 MB", "768 MB", "1024 MB", "1536 MB", "2048 MB", "Off"]),
    ("nightsched", &crate::night::SCHEDULES),
    ("lockscreen", &["Full list (cards)", "Icons only", "Hide sensitive content", "Don't show notifications"]),
    ("lock_left", &["Flashlight", "Camera", "Calculator", "Notes", "None"]),
    ("lock_right", &["Camera", "Flashlight", "Calculator", "Notes", "None"]),
    ("gridcols", &["4 columns, rows that fit", "4 x 4 (columns x rows)", "4 x 3", "3 x 4", "3 x 3", "2 columns, big icons"]),
    ("iconsize", &["Small", "Normal", "Large"]),
    ("gridtab", &["As many columns as fit", "7 columns", "6 columns", "5 columns", "4 columns", "3 columns"]),
    ("font_size", &["Small (85%)", "Default (100%)", "Large (115%)", "Extra Large (130%)"]),
    ("dev_oc", &["Balanced (960–2016 MHz)", "Smooth 60 FPS Lock (GPU min 216 MHz)", "Turbo Overclock Lock (CPU 2.02 GHz + GPU 320 MHz)", "Extreme Gaming Max (All-Core 2.02 GHz + 320 MHz)", "Cool Battery (1.49 GHz + GPU 216 MHz)"]),
    ("dev_gov", &["schedutil", "performance", "powersave", "userspace"]),
    ("dev_anim", &["Off (0x)", "0.5x", "1x (Default)", "1.5x", "2x"]),
    ("dev_prof", &["Cool (Battery)", "Balanced", "60 FPS Performance"]),
    ("dev_usb", &["MTP File Transfer", "USB HID Keyboard/Mouse", "USB Internet Tethering", "Charging & SSH Only"]),
    ("dev_bg", &["Standard limit", "At most 2 processes (Standby clean)", "At most 4 processes", "No background processes"]),
    ("dev_color", &["Disabled", "Monochromacy (Grayscale)", "Warm E-Paper Reading", "AMOLED High Contrast"]),
    ("netmode", &["4G/3G/2G Auto", "4G/3G", "4G only", "3G only", "2G only"]),
    ("apn_auth", &["None", "PAP", "CHAP", "PAP or CHAP"]),
    ("apn_ip", &["IPv4/IPv6", "IPv4 only", "IPv6 only"]),
    ("auto_theme", &["Off", "Time of day (dark 19:00-07:00)", "Sunset to sunrise"]),
    ("auto_wall", &["Off", "Petal", "Lagoon", "Dune", "Bloom", "Graphite", "Aurora", "Ember", "Ocean", "Moss", "Dusk", "Midnight"]),
    ("navswap", &["Normal", "Back on right (swapped)"]),
    ("powerlong", &["Power menu (default)", "Flashlight", "Camera", "Turn screen off"]),
    ("sched_power", &["Off", "Restart", "Shutdown"]),
    ("guest_limit", &["No limit", "15 minutes", "30 minutes", "1 hour", "2 hours"]),
];

fn netmode_label(m: &str) -> &'static str {
    match m {
        "4g|3g" => "4G/3G",
        "4g" => "4G only",
        "3g" => "3G only",
        "2g" => "2G only",
        _ => "4G/3G/2G Auto",
    }
}

fn netmode_key(label: &str) -> &'static str {
    match label {
        "4G/3G" => "4g|3g",
        "4G only" => "4g",
        "3G only" => "3g",
        "2G only" => "2g",
        _ => "4g|3g|2g",
    }
}

fn cached_apn() -> crate::radios::Apn {
    MOBILE.with(|m| m.borrow().as_ref().map(|i| i.apn.clone())).unwrap_or_default()
}

fn first_line(s: &str) -> String {
    let t = s.lines().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or("");
    t.chars().take(180).collect()
}

fn reg_label(r: &str) -> &'static str {
    match r {
        "home" => "Registered (home)",
        "roaming" => "Registered (roaming)",
        "searching" => "Searching for service",
        "denied" => "Registration denied",
        "idle" => "Not registered",
        "unknown" | "" => "Unknown",
        _ => "Registered",
    }
}

fn tech_name(t: &str) -> String {
    let mut out: Vec<&'static str> = Vec::new();
    for p in t.split_whitespace() {
        let l = p.to_ascii_lowercase();
        let n = match l.as_str() {
            "lte" => "LTE (4G)",
            "gsm" | "gsm-compact" => "GSM (2G)",
            "umts" | "hsdpa" | "hsupa" | "hspa" | "hspa+" => "UMTS/HSPA (3G)",
            "5gnr" | "nr5g" => "5G NR",
            "cdma" | "evdo" | "evdo0" | "evdoa" | "evdob" => "CDMA",
            _ => continue,
        };
        if !out.contains(&n) {
            out.push(n);
        }
    }
    if out.is_empty() {
        "No service".into()
    } else {
        out.join(", ")
    }
}

fn own_uid() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("Uid:")).and_then(|v| v.split_whitespace().next().and_then(|x| x.parse().ok())))
        .unwrap_or(u32::MAX)
}

fn sound_label(path: &str) -> String {
    let p = std::path::Path::new(path);
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or(path);
    let parent = p.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).unwrap_or("");
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{name} · {parent}")
    }
}

fn opt(st: &State, k: &str) -> String {
    if k == "lang" {
        let cur = crate::i18n::current();
        return crate::i18n::languages().iter().find(|(c, _)| *c == cur).map(|(_, n)| n.to_string()).unwrap_or_else(|| "English".into());
    }
    if k == "lockscreen" {
        // old installs stored "Show all notifications"/"Don't show notifications"
        return match st.store.data.prefs.get("lockscreen").map(|s| s.as_str()) {
            Some("Icons only") => "Icons only",
            Some("Hide sensitive content") => "Hide sensitive content",
            Some("Don't show notifications") => "Don't show notifications",
            _ => "Full list (cards)",
        }.into();
    }
    if k == "font_size" {
        let sc = st.store.data.prefs.get("font_scale").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
        return if sc <= 0.9 { "Small (85%)" } else if sc <= 1.07 { "Default (100%)" } else if sc <= 1.22 { "Large (115%)" } else { "Extra Large (130%)" }.into();
    }
    if k == "dev_oc" {
        let raw = std::fs::read_to_string("/var/lib/cheip/oc-mode").ok().map(|s| s.trim().to_string())
            .or_else(|| st.store.data.prefs.get("oc_mode").cloned())
            .unwrap_or_else(|| "balanced".into());
        return match raw.as_str() {
            "smooth60" => "Smooth 60 FPS Lock (GPU min 216 MHz)",
            "turbo" => "Turbo Overclock Lock (CPU 2.02 GHz + GPU 320 MHz)",
            "extreme" => "Extreme Gaming Max (All-Core 2.02 GHz + 320 MHz)",
            "cool" => "Cool Battery (1.49 GHz + GPU 216 MHz)",
            _ => "Balanced (960–2016 MHz)",
        }.into();
    }
    if k == "dev_bg" {
        return st.store.data.prefs.get("dev_bg").cloned().unwrap_or_else(|| {
            if pb(st, "standby_clean", false) { "At most 2 processes (Standby clean)".into() } else { "Standard limit".into() }
        });
    }
    if k == "dev_color" {
        return st.store.data.prefs.get("dev_color").cloned().unwrap_or_else(|| "Disabled".into());
    }
    if k == "dev_gov" {
        if let Ok(g) = std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor") {
            let g = g.trim();
            if !g.is_empty() {
                return g.to_string();
            }
        }
    }
    if k == "dev_anim" {
        let sc = st.store.data.prefs.get("anim_scale").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
        return if sc <= 0.01 { "Off (0x)" } else if sc <= 0.6 { "0.5x" } else if sc <= 1.1 { "1x (Default)" } else if sc <= 1.6 { "1.5x" } else { "2x" }.into();
    }
    if k == "dev_prof" {
        let p = st.store.data.prefs.get("perf_profile").and_then(|v| v.parse::<i32>().ok()).unwrap_or(1);
        return match p { 0 => "Cool (Battery)", 2 => "60 FPS Performance", _ => "Balanced" }.into();
    }
    if k == "dev_usb" {
        return if std::path::Path::new("/var/lib/cheip/usb-tether").exists() {
            "USB Internet Tethering"
        } else if std::path::Path::new("/var/lib/cheip/usb-hid").exists() {
            "USB HID Keyboard/Mouse"
        } else if std::path::Path::new("/var/lib/cheip/mtp").exists() {
            "MTP File Transfer"
        } else {
            "Charging & SSH Only"
        }.into();
    }
    if k == "netmode" {
        let live = MOBILE_MODES.with(|m| m.borrow().join("|"));
        let pref = st.store.data.prefs.get("net_mode").cloned().unwrap_or_default();
        let cur = if !live.is_empty() { live } else { pref };
        return netmode_label(&cur).into();
    }
    if k == "apn_auth" {
        let a = cached_apn();
        return match a.auth.as_str() {
            "pap" | "PAP" => "PAP",
            "chap" | "CHAP" => "CHAP",
            "pap,chap" | "PAP or CHAP" => "PAP or CHAP",
            _ => "None",
        }.into();
    }
    if k == "apn_ip" {
        let a = cached_apn();
        return match a.ip.as_str() {
            "ipv4" | "IPv4 only" => "IPv4 only",
            "ipv6" | "IPv6 only" => "IPv6 only",
            _ => "IPv4/IPv6",
        }.into();
    }
    if k == "auto_theme" {
        return match st.store.data.prefs.get("auto_theme").map(|s| s.as_str()) {
            Some("time") => "Time of day (dark 19:00-07:00)",
            Some("sunset") => "Sunset to sunrise",
            _ => "Off",
        }.into();
    }
    if k == "auto_wall" {
        let names = OPTIONS.iter().find(|(n, _)| *n == "auto_wall").map(|(_, v)| *v).unwrap_or(&[]);
        let idx = st.store.data.prefs.get("auto_wall").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
        return names.get(idx).copied().unwrap_or("Off").to_string();
    }
    if k == "navswap" {
        return if st.store.data.prefs.get("nav_swap").map(|v| v == "1").unwrap_or(false) { "Back on right (swapped)" } else { "Normal" }.into();
    }
    if k == "powerlong" {
        return match st.store.data.prefs.get("powerlong").map(|s| s.as_str()) {
            Some("torch") => "Flashlight",
            Some("camera") => "Camera",
            Some("screenoff") => "Turn screen off",
            _ => "Power menu (default)",
        }.into();
    }
    if k == "sched_power" {
        return match st.store.data.prefs.get("sched_power").map(|s| s.as_str()) {
            Some("restart") => "Restart",
            Some("shutdown") => "Shutdown",
            _ => "Off",
        }.into();
    }
    if k == "guest_limit" {
        return match st.store.data.prefs.get("guest_limit").map(|s| s.as_str()) {
            Some("15") => "15 minutes",
            Some("30") => "30 minutes",
            Some("60") => "1 hour",
            Some("120") => "2 hours",
            _ => "No limit",
        }.into();
    }
    if let Some(kind) = k.strip_prefix("def_") {
        let id = st.store.data.prefs.get(k).cloned().unwrap_or_default();
        let name = crate::linux_apps::handlers(kind).into_iter().find(|(h, _)| *h == id).map(|(_, n)| n).unwrap_or_else(|| "Built-in".into());
        return name;
    }
    if k == "priv_dns" {
        return match st.store.data.prefs.get("priv_dns").map(|s| s.as_str()) {
            Some(v) if v.starts_with("host:") => format!("Custom: {}", &v[5..]),
            Some("auto") => "Automatic (opportunistic)".into(),
            _ => "Off".into(),
        };
    }
    if let Some(v) = st.store.data.prefs.get(k) {
        return v.clone();
    }
    match k {
        // older switch: on = camera
        "powerapp" => if st.store.data.prefs.get("powercam").map(|v| v == "1").unwrap_or(false) { "Camera".into() } else { "Off".into() },
        "lock_left" => "Flashlight".into(),
        // rows that fit the screen: 4 x 4 forced was cramped on 480x854
        "gridcols" => "4 columns, rows that fit".into(),
        "iconsize" => "Normal".into(),
        "lock_right" => "Camera".into(),
        _ => OPTIONS.iter().find(|(n, _)| *n == k).map(|(_, v)| v[0].to_string()).unwrap_or_default(),
    }
}

/// Choices for a list row: fixed ones, languages, or any app for the shortcuts
fn opt_list(ui: &AppWindow, _st: &State, k: &str) -> Vec<String> {
    use slint::Model;
    match k {
        "lang" => crate::i18n::languages().into_iter().map(|(_, n)| n.to_string()).collect(),
        "lock_left" | "lock_right" | "powerapp" => {
            let mut v: Vec<String> = vec![if k == "powerapp" { "Off" } else { "None" }.into(), "Flashlight".into(), "Camera".into()];
            let mut apps: Vec<String> = ui.global::<Shell>().get_apps().iter()
                .filter(|a| a.id.as_str() != "camera")
                .map(|a| a.name.to_string())
                .collect();
            apps.sort();
            apps.dedup();
            v.extend(apps);
            v
        }
        k if k.starts_with("def_") => {
            let kind = &k[4..];
            let mut v = vec!["Built-in".to_string()];
            v.extend(crate::linux_apps::handlers(kind).into_iter().map(|(_, n)| n));
            v
        }
        _ => OPTIONS.iter().find(|(n, _)| *n == k).map(|(_, v)| v.iter().map(|x| x.to_string()).collect()).unwrap_or_default(),
    }
}

fn opt_title(k: &str) -> &'static str {
    match k {
        "lang" => "Languages",
        "lock_left" => "Left shortcut",
        "lock_right" => "Right shortcut",
        "lockscreen" => "Lock screen notifications",
        "powerapp" => "Press power twice to open",
        "nightsched" => "Night Light turns on",
        "gridcols" | "gridtab" => "Home grid",
        "iconsize" => "Icon size",
        "font_size" => "Font size",
        "zram" => "ZRAM swap size",
        "dev_oc" => "CPU / GPU Overclock & Boost",
        "dev_gov" => "CPU governor",
        "dev_anim" => "Animation scale",
        "dev_prof" => "Performance profile",
        "dev_usb" => "Default USB configuration",
        "dev_bg" => "Background process limit",
        "dev_color" => "Simulate color space",
        "netmode" => "Preferred network mode",
        "apn_auth" => "APN authentication",
        "apn_ip" => "APN protocol",
        "auto_theme" => "Auto dark/light theme",
        "auto_wall" => "Auto wallpaper",
        "navswap" => "Swap Back and Recents",
        "powerlong" => "Long-press Power button",
        "sched_power" => "Scheduled power",
        "guest_limit" => "Session time limit",
        "def_web" => "Web links",
        "def_video" => "Video",
        "def_audio" => "Audio",
        "def_image" => "Images",
        "def_pdf" => "PDF documents",
        "priv_dns" => "Private DNS",
        _ => "Choose",
    }
}

/// A choice from the sheet: saved and applied
fn opt_picked(ui: &AppWindow, s: &mut State, k: &str, val: &str) {
    if k == "lang" {
        let Some(code) = crate::i18n::languages().iter().find(|(_, n)| *n == val).map(|(c, _)| c.to_string()) else { return };
        s.store.data.prefs.insert("lang".into(), code.clone());
        s.store.save();
        // a moment of "Changing language" first, so the switch never looks
        // like a freeze; then every word changes in place, no restart
        let g = ui.global::<Settings>();
        g.set_lang_busy(true);
        let w = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(80), move || {
            crate::i18n::set(&code);
            let Some(ui) = w.upgrade() else { return };
            crate::controller::sync_kbd_for_system_lang(&ui, &code);
            if let Some(st) = shared() {
                if let Ok(s) = st.try_borrow() {
                    crate::controller::push_all(&ui, &s);
                    show(&ui, &s);
                }
            }
            let w2 = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(600), move || {
                if let Some(ui) = w2.upgrade() {
                    ui.global::<Settings>().set_lang_busy(false);
                }
            });
        });
        return;
    }
    if k == "auto_theme" {
        let v = if val.starts_with("Time") { "time" } else if val.starts_with("Sunset") { "sunset" } else { "off" };
        s.store.data.prefs.insert("auto_theme".into(), v.into());
        s.store.save();
        let w = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
            if let Some(ui) = w.upgrade() {
                crate::ctl_style::auto_tick(&ui);
                refresh(&ui);
            }
        });
        return;
    }
    if k == "auto_wall" {
        let names = OPTIONS.iter().find(|(n, _)| *n == "auto_wall").map(|(_, v)| *v).unwrap_or(&[]);
        let idx = names.iter().position(|x| *x == val).unwrap_or(0);
        if idx == 0 {
            s.store.data.prefs.insert("auto_wall".into(), "off".into());
        } else {
            s.store.data.prefs.insert("auto_wall".into(), idx.to_string());
        }
        s.store.save();
        let w = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
            if let Some(ui) = w.upgrade() {
                crate::ctl_style::auto_tick(&ui);
                refresh(&ui);
            }
        });
        return;
    }
    if let Some(kind) = k.strip_prefix("def_") {
        let id = if val == "Built-in" {
            String::new()
        } else {
            crate::linux_apps::handlers(kind).into_iter().find(|(_, n)| n == val).map(|(h, _)| h).unwrap_or_default()
        };
        if id.is_empty() {
            s.store.data.prefs.remove(k);
        } else {
            s.store.data.prefs.insert(k.to_string(), id);
        }
        s.store.save();
        toast(ui, &format!("{}: {val}", opt_title(k)));
        return;
    }
    if k == "navswap" {
        let swap = val.starts_with("Back on right");
        s.store.data.prefs.insert("nav_swap".into(), if swap { "1" } else { "0" }.into());
        s.store.save();
        ui.global::<Sys>().set_nav_swap(swap);
        return;
    }
    if k == "powerlong" {
        let v = if val.starts_with("Flash") { "torch" } else if val.starts_with("Camera") { "camera" } else if val.starts_with("Turn screen") { "screenoff" } else { "menu" };
        s.store.data.prefs.insert("powerlong".into(), v.into());
        s.store.save();
        return;
    }
    if k == "sched_power" {
        let v = if val.starts_with("Restart") { "restart" } else if val.starts_with("Shutdown") { "shutdown" } else { "off" };
        s.store.data.prefs.insert("sched_power".into(), v.into());
        s.store.save();
        if v != "off" {
            toast(ui, &format!("Scheduled {v} at {}", sched_time(s)));
        }
        return;
    }
    if k == "guest_limit" {
        let mins = if val.starts_with("15") { "15" } else if val.starts_with("30") { "30" } else if val.starts_with("1 hour") { "60" } else if val.starts_with("2") { "120" } else { "0" };
        s.store.data.prefs.insert("guest_limit".into(), mins.into());
        if s.store.data.prefs.get("guest_on").map(|v| v == "1").unwrap_or(false) && mins != "0" {
            s.store.data.prefs.insert("guest_started".into(), chrono::Local::now().timestamp().to_string());
        }
        s.store.save();
        return;
    }
    if k == "priv_dns" {
        if val.starts_with("Custom") {
            let cur = s.store.data.prefs.get("priv_dns").cloned().unwrap_or_default();
            let host = cur.strip_prefix("host:").unwrap_or("").to_string();
            open_prompt(ui, "dns:host", "Private DNS provider hostname", &host, "e.g. dns.google", false);
            return;
        }
        let mode = if val.starts_with("Automatic") { "auto" } else { "off" };
        if s.live {
            let args: [&str; 2] = ["dns", mode];
            match sys::helper_try(&args) {
                Ok(_) => {
                    s.store.data.prefs.insert("priv_dns".into(), mode.into());
                    s.store.save();
                    toast(ui, &format!("Private DNS: {val}"));
                }
                Err(e) => toast(ui, &format!("Private DNS not changed: {}", first_line(&e))),
            }
        } else {
            s.store.data.prefs.insert("priv_dns".into(), mode.into());
            s.store.save();
            toast(ui, &format!("Private DNS: {val} (demo)"));
        }
        return;
    }
    s.store.data.prefs.insert(k.to_string(), val.to_string());
    if k == "powerapp" {
        s.store.data.prefs.insert("powercam".into(), if val == "Off" { "0" } else { "1" }.into());
    }
    s.store.save();
    if matches!(k, "lock_left" | "lock_right" | "lockscreen") {
        apply_lock(ui, s);
    }
    if matches!(k, "gridcols" | "gridtab" | "iconsize") {
        apply_grid(ui, s);
    }
    if k == "nightsched" {
        let w = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
            if let Some(ui) = w.upgrade() {
                crate::controller::update_night(&ui);
            }
        });
    }
    if k == "font_size" {
        let sc: f32 = if val.contains("85") { 0.85 } else if val.contains("115") { 1.15 } else if val.contains("130") { 1.30 } else { 1.0 };
        s.store.data.prefs.insert("font_scale".into(), format!("{sc:.2}"));
        s.store.save();
        ui.global::<Style>().set_font_scale(sc);
        ui.global::<Theme>().set_font_scale(sc);
        toast(ui, &format!("Font size: {val}"));
    }
    if k == "zram" {
        let mb: &str = if val.starts_with("512") { "512" } else if val.starts_with("768") { "768" } else if val.starts_with("1024") { "1024" } else if val.starts_with("1536") { "1536" } else if val.starts_with("2048") { "2048" } else { "0" };
        let mb_s = mb.to_string();
        if s.live {
            std::thread::spawn(move || { crate::system::helper(&["zram", &mb_s]); });
        }
        toast(ui, &format!("ZRAM swap set to {val}"));
    }
    if k == "dev_oc" {
        let mode = if val.starts_with("Smooth") { "smooth60" }
            else if val.starts_with("Turbo") { "turbo" }
            else if val.starts_with("Extreme") { "extreme" }
            else if val.starts_with("Cool") { "cool" }
            else { "balanced" };
        s.store.data.prefs.insert("oc_mode".into(), mode.into());
        s.store.save();
        let m = mode.to_string();
        if s.live {
            std::thread::spawn(move || { crate::system::helper(&["oc", &m]); });
        }
        toast(ui, &format!("Overclock mode: {val}"));
    }
    if k == "dev_bg" {
        let clean = !val.starts_with("Standard");
        s.store.data.prefs.insert("standby_clean".into(), if clean { "1" } else { "0" }.into());
        s.store.save();
        ui.global::<Sys>().set_standby_clean(clean);
        toast(ui, &format!("Background limit: {val}"));
    }
    if k == "dev_color" {
        let sysg = ui.global::<Sys>();
        if val.starts_with("Monochromacy") {
            sysg.set_reading_mode(true);
            sysg.set_ereader_mode(false);
        } else if val.starts_with("Warm") {
            sysg.set_reading_mode(false);
            sysg.set_ereader_mode(true);
        } else if val.starts_with("AMOLED") {
            sysg.set_reading_mode(false);
            sysg.set_ereader_mode(false);
            ui.global::<Style>().invoke_set_scheme(5);
        } else {
            sysg.set_reading_mode(false);
            sysg.set_ereader_mode(false);
            if ui.global::<Style>().get_scheme() == 5 {
                ui.global::<Style>().invoke_set_scheme(0);
            }
        }
        toast(ui, &format!("Color space: {val}"));
    }
    if k == "dev_gov" {
        let gov = val.to_string();
        if s.live {
            std::thread::spawn(move || {
                crate::system::helper(&["governor", &gov]);
            });
        }
        toast(ui, &format!("CPU governor set to {val}"));
    }
    if k == "dev_anim" {
        let sc: f32 = if val.starts_with("Off") { 0.0 } else if val.starts_with("0.5") { 0.5 } else if val.starts_with("1.5") { 1.5 } else if val.starts_with("2") { 2.0 } else { 1.0 };
        s.store.data.prefs.insert("anim_scale".into(), format!("{sc:.1}"));
        // keep Accessibility > Remove animations in sync with the scale
        if sc <= 0.01 {
            s.store.data.prefs.insert("noanim".into(), "1".into());
            crate::controller::set_no_anim_pref(ui, true);
        } else {
            s.store.data.prefs.remove("noanim");
            crate::controller::set_no_anim_pref(ui, false);
        }
        s.store.save();
        ui.global::<Theme>().set_anim_scale(sc);
        toast(ui, &format!("Animation scale: {val}"));
    }
    if k == "dev_prof" {
        let idx = if val.starts_with("Cool") { 0 } else if val.starts_with("60") { 2 } else { 1 };
        let w = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
            if let Some(ui) = w.upgrade() {
                crate::controller::set_perf_profile(&ui, idx);
            }
        });
    }
    if k == "dev_usb" {
        let mode = val.to_string();
        let w = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
            let Some(ui) = w.upgrade() else { return };
            match mode.as_str() {
                "MTP File Transfer" => crate::controller::set_usb_files(&ui, true),
                "USB HID Keyboard/Mouse" => ui.global::<crate::GadgetsG>().invoke_toggle_hid(true),
                "USB Internet Tethering" => ui.global::<crate::GadgetsG>().invoke_toggle_tether(true),
                _ => {
                    crate::controller::set_usb_files(&ui, false);
                    ui.global::<crate::GadgetsG>().invoke_toggle_hid(false);
                    ui.global::<crate::GadgetsG>().invoke_toggle_tether(false);
                }
            }
        });
    }
    if k == "netmode" {
        let mode = netmode_key(val).to_string();
        let val_s = val.to_string();
        s.store.data.prefs.insert("net_mode".into(), mode.clone());
        s.store.save();
        MOBILE_MODES.with(|m| *m.borrow_mut() = mode.split('|').map(String::from).collect());
        let live = s.live;
        busy_then("opt:netmode", move || {
            if !live {
                return Some(format!("Network mode: {val_s} (demo)"));
            }
            match crate::modem::set_allowed_modes(&mode) {
                Ok(()) => Some(format!("Network mode set to {val_s}")),
                Err(e) => Some(format!("Network mode not changed: {}", first_line(&e))),
            }
        });
    }
    if k == "apn_auth" || k == "apn_ip" {
        let mut a = MOBILE.with(|m| m.borrow().as_ref().map(|i| i.apn.clone())).unwrap_or_default();
        if k == "apn_auth" {
            a.auth = match val {
                "PAP" => "pap",
                "CHAP" => "chap",
                "PAP or CHAP" => "pap,chap",
                _ => "none",
            }.into();
        } else {
            a.ip = match val {
                "IPv4 only" => "ipv4",
                "IPv6 only" => "ipv6",
                _ => "ipv4v6",
            }.into();
        }
        MOBILE.with(|m| {
            if let Some(i) = m.borrow_mut().as_mut() {
                i.apn = a.clone();
            }
        });
        let live = s.live;
        let a2 = a.clone();
        let what = opt_title(k);
        let val_s = val.to_string();
        busy_then("opt:apn", move || {
            if !live {
                return Some(format!("{what}: {val_s} (demo)"));
            }
            match crate::radios::set_apn(&a2) {
                Ok(()) => Some(format!("{what}: {val_s}")),
                Err(e) => Some(format!("APN not saved: {}", first_line(&e))),
            }
        });
    }
}

/// App id for a shortcut chosen by name ("Flashlight" is the torch tile)
pub fn shortcut_target(ui: &AppWindow, label: &str) -> String {
    use slint::Model;
    match label {
        "Flashlight" => "torcia".into(),
        "Camera" => "camera".into(),
        "None" | "Off" | "" => String::new(),
        name => ui.global::<Shell>().get_apps().iter().find(|a| a.name.as_str() == name || a.name.as_str() == crate::i18n::tr(name)).map(|a| a.id.to_string()).unwrap_or_default(),
    }
}

fn shortcut_glyph(ui: &AppWindow, id: &str) -> slint::SharedString {
    use slint::Model;
    let i = ui.global::<crate::Icons>();
    match id {
        "torcia" => i.get_torch(),
        "camera" => i.get_camera_f(),
        "" => "".into(),
        id => ui.global::<Shell>().get_apps().iter().find(|a| a.id.as_str() == id).map(|a| a.glyph.clone()).unwrap_or_default(),
    }
}


// ---------- Hardware the settings depend on ----------

#[derive(Clone, Copy, Default)]
struct Hw {
    light: bool,
    accel: bool,
    gps: bool,
}

/// What this device has, read once (sensors don't come and go)
fn hw() -> Hw {
    static HW: std::sync::OnceLock<Hw> = std::sync::OnceLock::new();
    *HW.get_or_init(|| Hw { light: sys::has_light_sensor(), accel: sys::has_accelerometer(), gps: sys::has_gps() })
}

// ---------- Lock screen ----------

pub fn lock_type(st: &State) -> i32 {
    st.store.data.prefs.get("lock_type").and_then(|v| v.parse().ok()).filter(|t| (0..=2).contains(t)).unwrap_or(0)
}

fn lock_label(st: &State) -> &'static str {
    ["Swipe", "PIN", "Pattern"][lock_type(st) as usize]
}

/// The PIN or pattern is never kept as typed: a salted hash of it
pub fn lock_hash(code: &str) -> String {
    let salted = format!("cheip-os-lock:{code}");
    #[cfg(feature = "native")]
    {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(salted.as_bytes());
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
    #[cfg(not(feature = "native"))]
    {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        salted.hash(&mut h);
        format!("{:016x}", h.finish())
    }
}


/// Check a screen-lock code without side effects: used by the App Lock overlay
pub fn verify_lock_code(code: &str) -> bool {
    let Some(st) = shared() else { return false };
    // The vault knows the code: its key opens with it and with nothing else
    #[cfg(feature = "native")]
    if crate::vault::has_pin() {
        return crate::vault::check_pin(code);
    }
    let Ok(st) = st.try_borrow() else { return false };
    let kept = st.store.data.prefs.get("lock_hash").cloned();
    if kept.as_deref() == Some("vault") {
        return true;
    }
    kept.is_some_and(|h| h == lock_hash(code))
}

/// Lock screen choices to the UI (at start and after every change)
pub fn apply_lock(ui: &AppWindow, st: &State) {
    let s = ui.global::<Sys>();
    s.set_lock_type(lock_type(st));
    s.set_lock_len(st.store.data.prefs.get("lock_len").and_then(|v| v.parse().ok()).unwrap_or(0));
    let l = shortcut_target(ui, &opt(st, "lock_left"));
    let r = shortcut_target(ui, &opt(st, "lock_right"));
    s.set_lock_left_glyph(shortcut_glyph(ui, &l));
    s.set_lock_right_glyph(shortcut_glyph(ui, &r));
    s.set_lock_left(l.into());
    s.set_lock_right(r.into());
    let style = match opt(st, "lockscreen").as_str() {
        "Icons only" => 1,
        "Hide sensitive content" => 2,
        "Don't show notifications" => 3,
        _ => 0,
    };
    s.set_lock_notif_style(style);
    s.set_lock_notifs(style != 3);
}

thread_local! {
    /// the screen lock chosen while the current PIN is being checked
    static LOCK_NEXT: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

fn lock_choose(ui: &AppWindow, st: &mut State, kind: i32) {
    if kind == 0 {
        st.store.data.prefs.insert("lock_type".into(), "0".into());
        st.store.data.prefs.remove("lock_hash");
        // the saved passwords stay, no longer behind a code
        #[cfg(feature = "native")]
        crate::vault::set_pin(None);
        st.store.save();
        apply_lock(ui, st);
        toast(ui, "Screen lock: swipe");
    } else {
        let g = ui.global::<Settings>();
        g.set_lock_setup(kind);
        g.set_lock_setup_open(true);
    }
}

fn pb(st: &State, k: &str, def: bool) -> bool {
    st.store.data.prefs.get(k).map(|v| v == "1").unwrap_or(def)
}

fn sched_time(st: &State) -> String {
    st.store.data.prefs.get("sched_time").cloned().filter(|v| !v.is_empty()).unwrap_or_else(|| "03:00".into())
}

fn build(ui: &AppWindow, st: &State, page: &str) -> (String, Vec<SRow>) {
    let i = ui.global::<Icons>();
    let t = |id: &str| st.toggle_on(id);
    match page {
        "network" => {
            let mut v = vec![nav("nav:wifi", "Internet", if t("wifi") { "Wi-Fi on" } else { "Wi-Fi off" }, i.get_wifi_f())];
            if st.live && !sys::has_wifi() {
                v.push(act("act:wifirestart", "Restart the Wi-Fi chip", "It is not answering: no networks can be found", i.get_restart()));
            }
            let carrier = ui.global::<Settings>().get_modem_operator().to_string();
            let signal = ui.global::<Settings>().get_modem_signal().to_string();
            let state = ui.global::<Settings>().get_modem_state().to_string();
            let data_label = if state == "connected" { "Connected" } else if t("dati") { "Waiting for a data connection" } else { "Turn off data without turning off the modem" };
            v.extend([
                // no modem: the switch could only lie, so it is shown off with the reason
                if t("airplane") { offk("off:dati_airplane", "Mobile data", "Airplane mode") }
                else if st.modem_ok || sys::has_cell() || !state.is_empty() { sw("t:dati", "Mobile data", data_label, t("dati")) }
                else { offk("off:dati_nomodem", "Mobile data", "Modem not available") },
                sw("t:airplane", "Airplane mode", "Turns off all radios", t("airplane")),
                sw("t:adblock", "System ad blocker", "Zero-RAM /etc/hosts ad & tracker blocking", ui.global::<Sys>().get_adblock_on()),
                offk("off:hotspot", "Wi-Fi hotspot", "Not available: AP mode fails on this tablet's wcn36xx Wi-Fi (use USB tethering)"),
                val("opt:priv_dns", "Private DNS", &opt(st, "priv_dns")),
                if st.live && sys::helper_out(&["dns", "status"]).map(|s| s.trim() == "unsupported").unwrap_or(false) {
                    note("Private DNS (DNS-over-TLS) is unavailable on this image: it has no systemd-resolved resolver, so Off, Automatic and Custom only report that limitation")
                } else {
                    note("Private DNS encrypts lookups with DNS-over-TLS. Automatic uses the network's resolver opportunistically; Custom names a DoT provider such as dns.google")
                },
                h("SIM"),
                val("", "Carrier", if t("airplane") { "Airplane mode" } else if carrier.is_empty() { &state } else { &carrier }),
                val("", "Signal", if signal.is_empty() { "No signal" } else { &signal }),
                nav("nav:mobile", "SIM & mobile network", "Network mode, carriers, APN, data usage & SIM PIN", i.get_sim_f()),
            ]);
            ("Network & internet".into(), v)
        }
        "devices" => {
            let mut v = vec![sw("t:bt", "Bluetooth", "Headphones, speakers and cars", t("bt"))];
            if t("bt") {
                let devs = BT.with(|b| b.borrow().clone());
                let forget = BT_FORGET.with(|f| f.get());
                let paired: Vec<&sys::BtDev> = devs.iter().filter(|d| d.paired).collect();
                v.push(h("Paired devices"));
                if paired.is_empty() {
                    v.push(note("No paired devices"));
                }
                for d in &paired {
                    let sub = if forget {
                        "Tap to forget"
                    } else if BT_BUSY.with(|b| b.borrow().as_deref() == Some(d.mac.as_str())) {
                        "Connecting…"
                    } else if d.connected {
                        "Connected · tap to disconnect"
                    } else {
                        "Tap to connect"
                    };
                    v.push(nav(&format!("bt:{}", d.mac), &d.name, sub, i.get_bluetooth_f()));
                }
                if !paired.is_empty() {
                    v.push(act("act:btforget", if forget { "Done" } else { "Forget a device" }, "", i.get_bluetooth_f()));
                }
                v.push(h("Available devices"));
                let scanning = BT_SCANNING.with(|b| b.get());
                for d in devs.iter().filter(|d| !d.paired) {
                    let sub = if BT_BUSY.with(|b| b.borrow().as_deref() == Some(d.mac.as_str())) { "Pairing…" } else { "Tap to pair" };
                    v.push(nav(&format!("bt:{}", d.mac), &d.name, sub, i.get_bluetooth_f()));
                }
                v.push(act("act:btscan", if scanning { "Searching…" } else { "Pair new device" }, "Put the device in pairing mode first", i.get_search()));
            }
            v.push(h("USB & PC Companion"));
            v.push(sw("usb:files", "File transfer", "Your folders on the computer, over the cable", pb(st, "usb_files", false)));
            v.push(sw("usb:hid", "USB HID PC mode", "Macro Deck, Numpad & Touchpad over USB (no Windows driver)", ui.global::<Sys>().get_usb_hid()));
            v.push(sw("usb:tether", "USB Wi-Fi tethering", "Share tablet Wi-Fi to PC over USB cable", ui.global::<Sys>().get_usb_tether()));
            v.push(sw("x:webdrop", "Wi-Fi Web File Drop", "Send & receive files via browser on port 8080", ui.global::<Sys>().get_webdrop_on()));
            v.push(sw("x:mirror", "Live Screen Mirror (Tab → PC)", "Stream & remote-control tablet in PC browser (/mirror & /pc)", ui.global::<Sys>().get_mirror_on()));
            v.push(h("Printing"));
            v.push(nav("nav:printing", "Printing", "Network (IPP / AirPrint) printers, print jobs & test page", i.get_doc_f()));
            ("Connected devices".into(), v)
        }
        "apps" => {
            let mut v = vec![h("Recently opened")];
            for r in st.recents.iter().take(3) {
                v.push(nav(&format!("app:{}", r.id), &r.name, if r.android { "Android app" } else { "System app" }, glyph(ui, &r.id)));
            }
            if st.recents.is_empty() {
                v.push(note("No apps opened yet"));
            }
            let n = catalog().len();
            v.push(nav("nav:apps_all", &format!("See all {n} apps"), "", i.get_apps()));
            v.push(h("Default apps"));
            v.push(val("opt:def_web", "Web links", &opt(st, "def_web")));
            v.push(val("opt:def_video", "Video", &opt(st, "def_video")));
            v.push(val("opt:def_audio", "Audio", &opt(st, "def_audio")));
            v.push(val("opt:def_image", "Images", &opt(st, "def_image")));
            v.push(val("opt:def_pdf", "PDF documents", &opt(st, "def_pdf")));
            v.push(note("Built-in uses Cheip's own viewer or browser. Installed Linux apps that can open each kind appear in the list."));
            ("Apps".into(), v)
        }
        "apps_all" => {
            let v = catalog()
                .into_iter()
                .map(|(id, name, android, _)| {
                    let kind = if android { "Android app".to_string() } else if id.starts_with("linux.") { "Linux app".to_string() } else { format!("System app  ·  version {}", crate::appinfo::local(&id).version) };
                    nav(&format!("app:{id}"), &name, &kind, glyph(ui, &id))
                })
                .collect();
            ("All apps".into(), v)
        }
        "notifications" => {
            // Do Not Disturb, then every app with its own switch
            let mut v = vec![sw("t:dnd", "Do Not Disturb", "Silences calls and alerts", t("dnd")), h("Apps")];
            for (id, name, _) in crate::controller::SYSTEM_APPS.iter().filter(|a| !crate::controller::removed(a.0)) {
                let on = !crate::controller::notif_off(st, id);
                // Settings speaks for the system: updates of Cheip OS, Android starting
                let (name, what) = match *id {
                    "settings" => ("System and updates", "Updates of Cheip OS, Android"),
                    "store" => (*name, "App updates"),
                    "files" => (*name, "Downloads"),
                    _ => (*name, ""),
                };
                v.push(row(2, &format!("n:{id}"), name, if on { what } else { "Off" }, crate::controller::glyph(ui, id), on, 0.0));
            }
            v.push(h("History & blocking"));
            v.push(nav("nav:nothist", "Notification history", "Last 50 notifications", i.get_history_f()));
            v.push(nav("nav:blocklist", "Call & SMS blocklist", "Block calls and messages from chosen numbers", i.get_hangup_f()));
            ("Notifications".into(), v)
        }
        // The Display page on screen is drawn by hand in settings.slint: these
        // rows mirror it, so that search finds its entries
        "display" => ("Display & touch".into(), vec![
            sl("sl:brightness", "Brightness", ui.global::<Sys>().get_brightness()),
            sw("x:autobright", "Adaptive brightness", if hw().light { "Follows the light around you" } else { "Bright by day, dim at night" }, pb(st, "autobright", false)),
            if hw().accel || !st.live { sw("x:autorotate", "Auto-rotate screen", crate::system::dev_str("Apps turn with the phone, the home stays upright"), pb(st, "autorotate", false)) } else { off("Auto-rotate screen", "Needs a sensor driver") },
            sw("p:smart_rotate", "Smart floating rotate button", "Shows a 3s rotate corner button when Auto-rotate is off", pb(st, "smart_rotate", true)),
            sw("p:dt_sleep", "Double-tap to turn off screen", "Tap twice on the status bar, empty home, or lock screen", pb(st, "dt_sleep", true)),
            sw("p:dt_wake", "Double-tap to wake lock screen", "Tap twice while touch is active. After deep sleep, use the power button.", pb(st, "dt_wake", true)),
            sw("p:edge_panel", "Edge Quick Panel", "Subtle side handle for instant app switching & tools", ui.global::<Sys>().get_edge_panel()),
            sw("p:perf_hud", "Live Performance HUD", "Show floating FPS, CPU temperature, RAM & battery overlay", ui.global::<Sys>().get_perf_hud()),
            nav("nav:nightlight", "Night Light", "Tint, intensity and schedule", i.get_nightlight_f()),
            {
                let d = ui.global::<Sys>().get_display_size().clamp(0, 2);
                sl("sl:dispsize", &format!("Display size: {}", ["Small", "Default", "Large"][d as usize]), d as f32 / 2.0)
            },
            note("Makes everything on the screen smaller or larger"),
            val("", "Screen timeout", "Turn the screen off after a while"),
            val("", "Frame rate", "Dynamic, 30 or 60 fps (more on faster screens)"),
            val("opt:gridcols", "Home grid", &opt(st, "gridcols")),
            val("opt:iconsize", "Icon size", &opt(st, "iconsize")),
        ]),
        "nightlight" => {
            let mut v = vec![
                sw("p:nightlight", "Use Night Light", "Tints the screen amber, easier on the eyes at night", pb(st, "nightlight", false)),
                sl("sl:nightlevel", "Intensity", st.store.data.prefs.get("nightlevel").and_then(|v| v.parse().ok()).unwrap_or(0.5)),
                sw("p:night_reading", "Night reading (grayscale + strong blue-light cut)", "Grayscale plus a strong warm filter for night reading; Intensity sets how strong", pb(st, "night_reading", false)),
                h("Schedule"),
                val("opt:nightsched", "Turn on by itself", &opt(st, "nightsched")),
            ];
            if opt(st, "nightsched") == "Sunset to sunrise" {
                v.push(note("Sunset and sunrise where the Weather app shows you"));
            }
            ("Night Light".into(), v)
        }
        "a11y" => {
            let sysg = ui.global::<Sys>();
            let sty = ui.global::<Style>();
            ("Accessibility".into(), vec![
                h("Display & text"),
                val("opt:font_size", "Font size", &opt(st, "font_size")),
                sw("p:bold_text", "Bold text", "Makes labels and body text easier to read", sty.get_bold_text()),
                sw("p:extra_dim", "Extra dim", "Dims screen below minimum brightness for dark rooms", sysg.get_extra_dim()),
                sw("style:amoled", "High-contrast AMOLED black", "Pure black surfaces with crisp high-contrast accents", sty.get_scheme() == 5),
                sw("t:gray", "Color correction (Monochrome)", "Grayscale filter for eye comfort & reading", sysg.get_reading_mode()),
                h("Motion & interaction"),
                sw("p:noanim", "Remove animations", "Instant 0 ms transitions across the whole system", pb(st, "noanim", false)),
                sw("p:flat", "Reduce blur & transparency", "Flat solid surfaces for sharper contrast & 60 FPS", ui.global::<Theme>().get_flat()),
                sw("t:caffeine", "Keep screen awake", "Prevent automatic screen timeout while reading", sysg.get_caffeine()),
            ])
        }
        "security" => ("Security & privacy".into(), vec![
            h("Device unlock"),
            nav("nav:lockscreen", "Lock screen", lock_label(st), i.get_lock_f()),
            val("", "Saved passwords", if lock_type(st) == 0 { "Kept encrypted, but with no PIN or pattern anyone holding the unlocked storage can open them. Set a screen lock to protect them" } else { "Encrypted, opened only by your PIN or pattern after a restart" }),
            h("App protection"),
            nav("nav:applock", "App Lock", "Ask for your PIN or pattern before chosen apps open", i.get_lockopen_f()),
            nav("nav:privacy", "Privacy & app permissions", "Camera, microphone, location & notification switches in one place", i.get_shield_f()),
            h("Privacy"),
            note(crate::system::dev_str("No account, no ads, no tracking: nothing about you leaves the phone")),
        ]),
        "lockscreen" => ("Lock screen".into(), vec![
            h("Screen lock"),
            radio("lock:0", "Swipe", lock_type(st) == 0),
            radio("lock:1", "PIN", lock_type(st) == 1),
            radio("lock:2", "Pattern", lock_type(st) == 2),
            h("Shortcuts"),
            val("opt:lock_left", "Left shortcut", &opt(st, "lock_left")),
            val("opt:lock_right", "Right shortcut", &opt(st, "lock_right")),
            h("Notifications"),
            val("opt:lockscreen", "Notification style", &opt(st, "lockscreen")),
            note("Full list shows the cards with their content; Hide sensitive content hides the message text until you unlock"),
        ]),
        "location" => {
            let mode = st.store.data.prefs.get("loc_mode").cloned().unwrap_or_else(|| "high".into());
            let mut v = vec![
                // the same switch as the Location tile in quick settings
                sw("t:gps", "Use location", if hw().gps { "GPS of the modem" } else { "Works once the modem starts" }, t("gps")),
                h("Location mode"),
                radio("loc:high", "High accuracy (GPS + Wi-Fi)", mode != "device"),
                radio("loc:device", "Device only (GPS)", mode == "device"),
                note("Device only skips Wi-Fi lookups: slower indoors, nothing sent to a location service"),
                h("App location"),
            ];
            let apps: Vec<(String, String)> = catalog()
                .into_iter()
                .filter(|(id, _, android, _)| !*android && crate::perms::of(id).iter().any(|p| p.0 == "loc"))
                .map(|(id, name, _, _)| (id, name))
                .collect();
            if apps.is_empty() {
                v.push(note("No app asks for location"));
            }
            for (id, name) in &apps {
                let on = crate::perms::allowed(id, "loc");
                v.push(sw(&format!("ploc:{id}"), name, if on { "May use your location" } else { "Location is off" }, on));
            }
            v.push(note("Location for Android apps is managed inside Android"));
            ("Location".into(), v)
        }
        "system" => {
            let sysg = ui.global::<Sys>();
            let (zu, zt, fu, ft) = if st.live { sys::swap_parts() } else { (65, 512, 0, 0) };
            let mut v = vec![
                val("opt:lang", "Languages", &opt(st, "lang")),
                nav("nav:gestures", "Gestures", &format!("{}: {}", crate::i18n::tr("Press power twice"), if opt(st, "powerapp") == "Off" { crate::i18n::tr("nothing") } else { crate::i18n::tr(&opt(st, "powerapp")) }), i.get_gesture_f()),
                nav("nav:keyboard", "Keyboard", "Vibration, key popup", i.get_keyboard_f()),
                nav("nav:datetime", "Date & time", &ui.global::<Settings>().get_timezone(), i.get_clock_f()),
                nav("nav:update", "System update", "", i.get_update_f()),
            ];
            let _ = (zu, zt, fu, ft);
            v.extend([
                h("Performance"),
                if sysg.get_eco_on() {
                    val("", "Battery Saver on", &format!("{}, {}", crate::system::saver_words(), crate::i18n::tr("slower graphics, until you turn it off")))
                } else {
                    val("", "Processor", &sysg.get_cpu_clock())
                },
                val("", "Cores", &sysg.get_cores()),
                val("", "Graphics", &sysg.get_gpu_clock()),
            ]);
            // Graphics overclock: off with the reason until it can be turned on
            // safely. Deep sleep: read from this phone's processor. A phone
            // whose kernel already has the sleep states shows them as on; the
            // Lumia 735 keeps its switch off (it lived in the device tree and
            // could stop the phone from starting before any guard ran, 03/12)
            let lumia = gpu_oc_available() || !st.live;
            v.push(off("Graphics overclock", if lumia { crate::system::dev_str("Not safe on this phone yet: it could stop it from starting") } else { crate::system::dev_str("Not available on this phone yet") }));
            let deep = idle_states();
            v.push(if lumia {
                off("Deep sleep", crate::system::dev_str("Not safe on this phone yet: it could stop it from starting"))
            } else if deep.is_empty() {
                off("Deep sleep", crate::system::dev_str("Not available on this phone yet"))
            } else {
                val("", "Deep sleep", &format!("On: the processor rests between tasks ({})", deep.join(", ")))
            });
            // sleep with the screen off: only phones whose device ships it
            #[cfg(feature = "native")]
            if crate::ctl_sleep::available() {
                v.push(sw("x:autosleep", "Sleep with the screen off", "Much longer battery. Messages and notifications arrive when the phone wakes up", pb(st, "autosleep", true)));
            }
            v.extend([
                h("Automation & profiles"),
                val("opt:sched_power", "Scheduled power", &opt(st, "sched_power")),
                act("act:sched_time", "Scheduled time", &format!("{} · daily (24-hour)", sched_time(st)), i.get_timer_f()),
                nav("nav:backup", "Backup & restore", "Export or import your Cheip OS settings", i.get_backup_f()),
                nav("nav:guest", "Guest / Kids profile", "Hide apps and set a session time limit", i.get_users_f()),
                h("More"),
                nav("nav:developer", "Developer options", "FPS, animations, CPU governor, tools, reboot modes", i.get_tune()),
                nav("nav:reset", "Reset options", "", i.get_restart()),
            ]);
            // dual boot: only where the other system's boot partition is
            if !st.live || sys::has_windows_boot() {
                v.push(act("act:windows", "Restart into Windows Phone", if WIN_ARMED.with(|e| e.get()) { "Tap again to restart now" } else { "Windows starts first after this" }, i.get_restart()));
            }
            if let Some(m) = sys::sd_mount() {
                v.push(nav("nav:sdcard", "microSD card", &format!("Mounted at {}", m.display()), i.get_sd_f()));
            }
            ("System".into(), v)
        }
        "gestures" => ("Gestures".into(), vec![
            h("System navigation"),
            radio("navbtn:1", "3-button navigation", ui.global::<Sys>().get_nav_buttons()),
            radio("navbtn:0", "Gesture navigation", !ui.global::<Sys>().get_nav_buttons()),
            val("opt:navswap", "Swap Back and Recents", &opt(st, "navswap")),
            h("Quick actions"),
            val("opt:powerapp", "Press power twice", &format!("Opens: {}", opt(st, "powerapp"))),
            val("opt:powerlong", "Long-press Power button", &opt(st, "powerlong")),
            sw("p:three_finger_shot", "3-finger swipe screenshot", "Swipe down with 3 fingers anywhere to take a screenshot", pb(st, "three_finger_shot", true)),
            sw("p:vol_skip", "Hold Volume to skip track", "Hold Vol+ / Vol− while screen is off to skip music", pb(st, "vol_skip", true)),
        ]),
        "datetime" => {
            let auto = pb(st, "autotime", true);
            let now = chrono::Local::now();
            let mut v = vec![
                sw("x:autotime", "Set time automatically", "From the internet, when there is a connection", auto),
            ];
            if !auto {
                v.push(act("act:setdt", "Set date and time", &now.format("%d %b %Y, %H:%M").to_string(), i.get_calendar_f()));
            }
            v.push(act("act:tz", "Time zone", &ui.global::<Settings>().get_timezone(), i.get_world_f()));
            v.push(sw("p:h24", "Use 24-hour format", "13:00", pb(st, "h24", true)));
            ("Date & time".into(), v)
        }
        "reset" => ("Reset options".into(), vec![
            act("act:resetnet", "Reset Wi-Fi, mobile & Bluetooth", "Forget saved networks and paired devices", i.get_wifi_off()),
            act("act:resetprefs", "Reset app preferences", "Settings go back to their defaults, some after a restart. The screen lock stays", i.get_tune()),
            danger("act:erase", "Erase all data", if ERASE_ARMED.with(|e| e.get()) { "Tap again to erase notes, messages, calls and alarms" } else { "Notes, messages, contacts, alarms" }),
        ]),
        "developer" => {
            let sysg = ui.global::<Sys>();
            let wifi_ip = crate::ctl_gadgets::local_wifi_ip();
            let sz = ui.window().size();
            let sw_dp = sz.width.min(sz.height);
            let temp_s = if sysg.get_cpu_temp() > 0 { format!(" · {}°C", sysg.get_cpu_temp()) } else { String::new() };
            let oc_row = if oc_available() || !st.live {
                sw("x:overclock", "Overclock", if std::path::Path::new("/var/lib/cheip/oc-crashed").exists() { crate::system::dev_str("Turned off: the phone restarted while testing it") } else { "Faster top speeds for this processor. Warmer, more battery; turns itself off after a crash" }, oc_on(st))
            } else {
                off("Overclock", "Not available on this processor")
            };
            let rows = vec![
                h("Memory & Bug Reports"),
                val("", "Memory (RAM & ZRAM Swap)", &format!("{} / {} MB  ·  Swap {}/{} MB", sysg.get_mem_used(), sysg.get_mem_total(), sysg.get_swap_used(), sysg.get_swap_total())),
                sl("sl:zram", &format!("ZRAM compressed swap size: {}", mb_label(zram_steps()[zram_step(st)])), zram_step(st) as f32 / 4.0),
                note("More apps stay open: memory they are not using is compressed in RAM. Fast, nothing written to storage"),
                act("act:clear_ram", "Running services · Free RAM now", "Flush Linux page cache & reclaim background memory", i.get_restart()),
                nav("nav:procs", "Running processes", "Real memory (RSS) per process · stop user apps safely", i.get_tabs_f()),
                act("act:clear_caches", "Clear app, thumbnail & shader caches", "Delete regenerable cache files in your home and report the freed space", i.get_trash_f()),
                act("act:bugreport", "Take bug report", "Save full logs, kernel dmesg, modem & GPU stats to ~/Downloads", i.get_download()),
                act("act:open_log", "System tracing & live logs", "Inspect live kernel, battery, Wi-Fi, USB and GPU logs", i.get_code_f()),
                val("", "OEM unlocking (Bootloader)", "Unlocked · lk2nd Binary 6 active"),
                h("Debugging"),
                val("", "USB debugging (SSH / NCM)", "ssh cheip@172.16.42.1 (port 22) · use your device password"),
                val("", "Wireless debugging (Wi-Fi SSH)", &if wifi_ip.is_empty() { "Connect to Wi-Fi to see LAN SSH IP".into() } else { format!("ssh cheip@{wifi_ip} (port 22) · use your device password") }),
                sw("x:remote", "USB repair / root shell access", "Enable USB rescue access on next boot", std::path::Path::new("/var/lib/cheip/remote-on").exists()),
                sw("p:stay_awake", "Stay awake while charging", "The screen never sleeps while the charger is connected", pb(st, "stay_awake", false)),
                h("Networking"),
                val("opt:dev_usb", "Default USB configuration", &opt(st, "dev_usb")),
                h("Hardware Overclock & GPU Rendering"),
                if sysg.get_eco_on() {
                    val("", "Battery Saver on", &format!("{}, {}", crate::system::saver_words(), crate::i18n::tr("slower graphics, until you turn it off")))
                } else {
                    {
                        let steps = cpu_steps(st);
                        let k = cpu_khz(st, &steps);
                        let idx = steps.iter().position(|x| *x == k).unwrap_or(0);
                        sl("sl:cpu", &format!("CPU top speed: {}{}", khz_label(k), if oc_on(st) && k > khz_list("scaling_available_frequencies").into_iter().max().unwrap_or(1190400) { " (overclock)" } else { "" }), idx as f32 / (steps.len().max(2) - 1) as f32)
                    }
                },
                oc_row,
                val("opt:dev_oc", "CPU / GPU Overclock & Frequency Lock", &opt(st, "dev_oc")),
                val("opt:dev_gov", "CPU frequency governor", &opt(st, "dev_gov")),
                val("opt:dev_prof", "Thermal & power profile", &opt(st, "dev_prof")),
                val("", "Live SoC telemetry", &format!("{} · {}{}", sysg.get_cpu_clock(), sysg.get_gpu_clock(), temp_s)),
                sw("x:gpu_ui_off", "Use software (CPU) renderer for the interface", "Turn off the Skia OpenGL renderer; takes effect after a restart", std::path::Path::new("/var/lib/cheip/gpu-ui-off").exists()),
                h("Drawing"),
                sw("p:layout_bounds", "Show layout bounds", "Draw screen safe-area, status bar & center alignment guides", sysg.get_layout_bounds()),
                sw("p:show_taps", "Show taps & pointer location", "Draw a dot where you touch, with live X/Y and swipe delta", pb(st, "show_taps", false)),
                val("opt:dev_anim", "Window & transition animation scale", &opt(st, "dev_anim")),
                val("", "Smallest width", &format!("{sw_dp} px (adjust in Display size)")),
                val("opt:dev_color", "Simulate color space", &opt(st, "dev_color")),
                sw("style:dark", "Override force-dark", "Force dark Material theme across the shell", ui.global::<Theme>().get_dark()),
                h("Monitoring"),
                sw("p:fps", "Show refresh rate (FPS overlay)", "Live Skia/GPU frame rate and frame time readout", pb(st, "fps", false)),
                sw("p:net_speed", "Network speed indicator", "Live download/upload rate in the status bar (only while the screen is on)", pb(st, "net_speed", false)),
                sw("p:edge_light", "Edge lighting on new notifications", "Brief coloured edge glow; off in reduced-motion mode", pb(st, "edge_light", false)),
                h("Apps & Background Limits"),
                val("opt:dev_bg", "Background process limit", &opt(st, "dev_bg")),
                sw("p:standby_clean", "Don't keep background apps in Standby", "Close idle background apps 1 minute after screen off", sysg.get_standby_clean()),
                sw("p:android_autohib", "Auto-freeze Android container when idle", "Saves RAM & battery when Android apps aren't on screen", sysg.get_android_autohib()),
                h("Tools & Boot Modes"),
                act("act:open_terminal", "Linux Terminal", "Open interactive bash/sh console directly", i.get_code_f()),
                act("act:reboot_bl", "Reboot to Bootloader (lk2nd Fastboot)", "Restarts straight into lk2nd fastboot mode", i.get_restart()),
                act("act:reboot_rec", "Reboot to Recovery (TWRP)", "Restarts straight into recovery mode", i.get_restart()),
                h("Updates & Toggle"),
                sw("ch:test", "Test updates channel", "Receive newest builds first", if st.live { crate::update::channel() == "test" } else { pb(st, "ch_test", false) }),
                danger("act:dev_off", "Turn off Developer options", "Hide Developer options until tapping Build number 7 times again"),
            ];
            let _ = sw_dp;
            ("Developer options".into(), rows)
        }
        "devinfo" => {
            let mut rows = vec![act("act:refresh_devinfo", "Refresh", "Read current hardware values", i.get_restart())];
            let report = REPORT.with(|v| v.borrow().clone());
            if report.sections.is_empty() {
                rows.push(note("Reading device information…"));
            }
            for (title, fields) in report.sections {
                rows.push(h(&title));
                for (label, value) in fields { rows.push(val("", &label, &value)); }
            }
            (crate::i18n::tr("Device Info"), rows)
        }
        "about" => {
            let sysg = ui.global::<Sys>();
            let cores = std::fs::read_dir("/sys/devices/system/cpu").map(|d| d.flatten().filter(|e| { let n = e.file_name().to_string_lossy().to_string(); n.starts_with("cpu") && n[3..].chars().all(|c| c.is_ascii_digit()) && n.len() > 3 }).count()).unwrap_or(0);
            let top = sysg.get_cpu_clock().to_string();
            let top = top.rsplit("top ").next().unwrap_or("").to_string();
            let size = ui.window().size();
            let arch = if cfg!(target_arch = "aarch64") { "64-bit (aarch64)" } else if cfg!(target_arch = "arm") { "32-bit (armv7)" } else { std::env::consts::ARCH };
            (crate::system::dev_text("About phone"), vec![
                h("This device"),
                nav("nav:devinfo", "Device Info", "Hardware and battery details", i.get_chip_f()),
                val("act:devname", "Device name", &device_name(st)),
                val("", "Model", &sysg.get_model()),
                val("", "Processor", &if cores > 0 && !top.is_empty() && top != "Not reported" { format!("{cores} cores, up to {top}") } else if cores > 0 { format!("{cores} cores") } else { "Not reported".into() }),
                val("", "Memory", &format!("{} MB RAM · {} of {} MB in use · swap {} of {} MB in use", sysg.get_mem_total(), sysg.get_mem_used(), sysg.get_mem_total(), sysg.get_swap_used(), sysg.get_swap_total())),
                val("", "Storage", &ui.global::<Settings>().get_storage_total()),
                val("", "Screen", &format!("{} x {}", size.width.min(size.height), size.width.max(size.height))),
                h("Software"),
                val("", "Cheip OS version", &sysg.get_version()),
                val("", "System", arch),
                val("", "Kernel", &sysg.get_kernel()),
                val("act:build", "Build number", &format!("cheip-{}-mainline", crate::controller::VERSION)),
            ].into_iter().chain(credit_rows()).collect())
        }
        "procs" => {
            let mut v = vec![act("act:refresh_procs", "Refresh process list", "Read live memory (RSS) from /proc", i.get_refresh())];
            let procs = PROCS.with(|p| p.borrow().clone());
            if procs.is_empty() {
                v.push(note(if PROCS_BUSY.with(|b| b.get()) { "Reading processes…" } else { "No processes reported" }));
            } else {
                v.push(h("Processes by memory (RSS)"));
                for (pid, name, rss, killable) in &procs {
                    let mb = format!("{:.1} MB RSS · PID {pid}", *rss as f64 / 1048576.0);
                    if *killable {
                        v.push(act(&format!("kill:{pid}"), name, &format!("{mb} · tap to stop"), i.get_close()));
                    } else {
                        v.push(val("", name, &format!("{mb} · system")));
                    }
                }
                v.push(note("Only processes owned by your user can be stopped here. System services stay protected."));
            }
            ("Running processes".into(), v)
        }
        "printing" => {
            let busy = PRINT_BUSY.with(|b| b.get());
            let mut v: Vec<SRow> = vec![
                sw("p:cups", "Print service (CUPS)", "Stays off on idle boot; started when you print or open this page", CUPS_ON.with(|c| c.get())),
                act("act:cups_scan", if busy { "Working…" } else { "Find printers on the network" }, "LAN IPP / AirPrint / mDNS printers (ippfind, lpinfo)", i.get_search()),
            ];
            let printers = PRINTERS.with(|p| p.borrow().clone());
            if printers.is_empty() {
                v.push(note("No printers added yet"));
            } else {
                v.push(h("Printers"));
                for (name, state) in &printers {
                    v.push(act("act:print_test", &format!("Test page · {name}"), &format!("{state} · tap to print a test page"), i.get_doc_f()));
                }
            }
            let found = DISCOVERED.with(|d| d.borrow().clone());
            if !found.is_empty() {
                v.push(h("Found on the network"));
                for uri in found.iter().take(12) {
                    let short = uri.trim_start_matches("ipps://").trim_start_matches("ipp://").trim_start_matches("dnssd://");
                    v.push(act(&format!("cupsadd:{uri}"), short, "Tap to add this printer", i.get_plus_f()));
                }
            }
            v.push(act("act:cups_add", "Add printer by IP / IPP URL", "Example: 192.168.1.50 or ipp://192.168.1.50/ipp/print", i.get_plus_f()));
            let jobs = JOBS.with(|j| j.borrow().clone());
            if !jobs.is_empty() {
                v.push(h("Print jobs"));
                for (id, rest) in &jobs {
                    v.push(act(&format!("cupscancel:{id}"), &format!("Cancel job {id}"), rest, i.get_close()));
                }
            }
            v.push(h("Good to know"));
            v.push(note("Driverless printing works with IPP/AirPrint network printers (most Wi-Fi printers made after 2012)."));
            v.push(note("USB printers and older non-IPP printers need proprietary vendor drivers that cannot ship with Cheip OS."));
            v.push(note("From Files or Share, tap Print on a PDF, image or plain text file to send it to the first added printer."));
            ("Printing".into(), v)
        }
        "mobile" => {
            let info = MOBILE.with(|m| m.borrow().clone());
            let busy = MOBILE_BUSY.with(|b| b.get());
            let d = info.as_ref().map(|i| i.details.clone()).unwrap_or_default();
            let mut v: Vec<SRow> = Vec::new();
            v.push(h("SIM & signal"));
            v.push(val("", "Status", &format!("{} · {}", reg_label(&d.registration), tech_name(&d.tech))));
            let carrier = if d.operator.is_empty() {
                if d.sim_active { "SIM ready".to_string() } else { "No carrier".to_string() }
            } else if d.operator_code.is_empty() {
                d.operator.clone()
            } else {
                format!("{} ({})", d.operator, d.operator_code)
            };
            v.push(val("", "Carrier", &carrier));
            let dbm = d.signal_dbm.map(|x| format!(" · {x} dBm")).unwrap_or_default();
            let sig = if !st.live {
                "No modem (demo)".to_string()
            } else if info.is_some() {
                format!("{}%{dbm}", d.signal_pct.clamp(0, 100))
            } else {
                "Reading…".to_string()
            };
            v.push(val("", "Signal", &sig));
            v.push(val("", "Network code (MCC / MNC)", &if d.mcc.is_empty() { "Not reported".to_string() } else { format!("{} / {}", d.mcc, d.mnc) }));
            v.push(val("", "Packet service", &if d.packet.is_empty() { "Unknown".to_string() } else { d.packet.clone() }));
            let sim_status = if d.sim_lock.is_empty() {
                format!("{} · PIN {}", if d.sim_active { "Active" } else { "Not active" }, if d.pin_enabled { "enabled" } else { "disabled" })
            } else {
                format!("Locked: {}", d.sim_lock)
            };
            v.push(val("", "SIM status", &sim_status));
            v.push(val("", "ICCID", &if d.iccid.is_empty() { "Not reported".to_string() } else { d.iccid.clone() }));
            v.push(val("", "IMSI", &if d.imsi.is_empty() { "Not reported".to_string() } else { d.imsi.clone() }));
            v.push(val("", "IMEI", &if d.imei.is_empty() { "Not reported".to_string() } else { d.imei.clone() }));
            v.push(note("One physical SIM. VoLTE, 5G and dual SIM are not supported by this device and modem in Cheip OS."));

            v.push(h("Preferred network mode"));
            v.push(val("opt:netmode", "Preferred network mode", &opt(st, "netmode")));
            v.push(note("4G (LTE) carries calls and data on this modem. 2G/3G choices depend on what your carrier still serves."));

            v.push(h("Carrier selection"));
            let manual = st.store.data.prefs.get("manual_plmn").cloned().unwrap_or_default();
            v.push(radio("reg:auto", "Automatic", manual.is_empty()));
            let nets = MOBILE_NETS.with(|m| m.borrow().clone());
            for n in &nets {
                let title = if n.tech.is_empty() { n.name.clone() } else { format!("{} · {}", n.name, n.tech) };
                v.push(radio(&format!("reg:{}", n.code), &title, manual == n.code));
            }
            if !manual.is_empty() && !nets.iter().any(|n| n.code == manual) {
                v.push(radio(&format!("reg:{manual}"), &format!("Selected carrier ({manual})"), true));
            }
            v.push(act("act:scan", if busy { "Working…" } else { "Search for carriers" }, "Manual modem scan; picking one registers on that network", i.get_search()));
            if nets.is_empty() && manual.is_empty() {
                v.push(note("Tap Search for carriers to list the networks your modem can see."));
            }

            v.push(h("Mobile data"));
            v.push(sw("p:roaming", "Data roaming", "Allow mobile data while roaming (may cost extra)", info.as_ref().map(|x| x.roaming).unwrap_or(true)));
            let apn = info.as_ref().map(|x| x.apn.clone()).unwrap_or_default();
            v.push(h("Access Point Name (APN)"));
            v.push(val("act:apn_edit", "APN", if apn.apn.is_empty() { "Not set" } else { apn.apn.as_str() }));
            v.push(val("act:apn_user", "Username", if apn.username.is_empty() { "None" } else { apn.username.as_str() }));
            v.push(val("act:apn_pass", "Password", if apn.password.is_empty() { "None" } else { "Saved (tap to change)" }));
            v.push(val("opt:apn_auth", "Authentication", &opt(st, "apn_auth")));
            v.push(val("opt:apn_ip", "APN protocol", &opt(st, "apn_ip")));
            v.push(act("act:apn_reset", "Reset APN to carrier default", "Uses serviceproviders.xml and built-in Vietnam carrier fallbacks", i.get_restart()));
            v.push(note("Wrong APN settings stop mobile data. Change them only when your carrier asks you to."));

            v.push(h("SIM PIN lock"));
            let retries = if d.pin_retries >= 0 { d.pin_retries.to_string() } else { "unknown".to_string() };
            v.push(val("", "SIM PIN", &format!("{} · {} tries left", if d.pin_enabled { "Enabled" } else { "Disabled" }, retries)));
            v.push(act("act:pin_enable", "Enable SIM PIN", "Ask for the SIM PIN when the phone starts", i.get_lock_f()));
            v.push(act("act:pin_disable", "Disable SIM PIN", "Turn off the SIM PIN request", i.get_lockopen_f()));
            v.push(act("act:pin_change", "Change SIM PIN", "Enter the current PIN, then the new 4-8 digit PIN", i.get_keypad_f()));
            v.push(note("Three wrong PIN entries lock the SIM until the PUK code is entered. Keep your PUK safe."));

            v.push(h("Mobile data usage"));
            let base_rx = st.store.data.prefs.get("data_rx_base").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let base_tx = st.store.data.prefs.get("data_tx_base").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let (rx, tx) = info.as_ref().map(|x| (x.rx.saturating_sub(base_rx), x.tx.saturating_sub(base_tx))).unwrap_or((0, 0));
            v.push(val("", "Used since reset", &format!("↓ {} · ↑ {}", crate::files::human_size(rx), crate::files::human_size(tx))));
            v.push(act("act:usage_reset", "Reset usage counter", "Counts from zero from now on", i.get_refresh()));

            v.push(h("USSD"));
            v.push(act("act:ussd", "USSD codes & account balance", "Open Phone and dial codes like *100#; reply or cancel in the popup", i.get_phone_f()));
            ("SIM & mobile network".into(), v)
        }
        "ringtone" => {
            let cur_builtin = st.store.data.prefs.get("ringtone").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
            let custom = st.store.data.prefs.get("ringtone_custom").cloned().unwrap_or_default();
            let mut v: Vec<SRow> = vec![h("Built-in ringtones")];
            for (idx, name) in ["Lakeside", "Overtake", "Lumen"].iter().enumerate() {
                v.push(radio(&format!("ringtone:{idx}"), name, custom.is_empty() && cur_builtin == idx as i32));
            }
            v.push(h("Custom ringtone"));
            if !custom.is_empty() {
                v.push(note(&format!("Current custom ringtone: {}", sound_label(&custom))));
                v.push(act("act:ring_reset", "Reset to built-in ringtone", "Remove the custom file and use the built-in ringtone", i.get_restart()));
            }
            let files = SOUND_FILES.with(|f| f.borrow().clone());
            if files.is_empty() {
                v.push(note("No audio files found. Copy .wav, .ogg, .mp3, .m4a or .flac files to ~/Music or ~/Downloads, or use Files > Set as ringtone."));
            } else {
                v.push(h("Files in Music, Downloads & Cheip sounds"));
                for (idx, path) in files.iter().enumerate() {
                    let current = !custom.is_empty() && custom == *path;
                    v.push(act(&format!("snd:ring:{idx}"), &sound_label(path), if current { "Current custom ringtone · tap to preview" } else { "Tap to use as ringtone and preview" }, i.get_music()));
                }
            }
            v.push(note("A custom ringtone loops until you answer or reject the call. If the file is missing or cannot be decoded, Cheip falls back to the built-in ringtone."));
            ("Ringtone".into(), v)
        }
        "notifsound" => {
            let cur_builtin = st.store.data.prefs.get("p_notif_tone").or_else(|| st.store.data.prefs.get("notif_tone")).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
            let custom = st.store.data.prefs.get("notif_custom").cloned().unwrap_or_default();
            let mut v: Vec<SRow> = vec![h("Built-in notification sounds")];
            for (idx, name) in ["Pop", "Chime", "Drop"].iter().enumerate() {
                v.push(radio(&format!("notifsound:{idx}"), name, custom.is_empty() && cur_builtin == idx as i32));
            }
            v.push(h("Custom notification sound"));
            if !custom.is_empty() {
                v.push(note(&format!("Current custom sound: {}", sound_label(&custom))));
                v.push(act("act:notif_reset", "Reset to built-in notification sound", "Remove the custom file and use the built-in sound", i.get_restart()));
            }
            let files = SOUND_FILES.with(|f| f.borrow().clone());
            if files.is_empty() {
                v.push(note("No audio files found. Copy .wav, .ogg, .mp3, .m4a or .flac files to ~/Music or ~/Downloads, or use Files > Set as notification sound."));
            } else {
                v.push(h("Files in Music, Downloads & Cheip sounds"));
                for (idx, path) in files.iter().enumerate() {
                    let current = !custom.is_empty() && custom == *path;
                    v.push(act(&format!("snd:notif:{idx}"), &sound_label(path), if current { "Current custom sound · tap to preview" } else { "Tap to use as notification sound and preview" }, i.get_bell_f()));
                }
            }
            v.push(note("Used for messages and general notifications. If the file is missing or cannot be decoded, Cheip falls back to the built-in sound."));
            ("Notification sound".into(), v)
        }
        "nothist" => {
            let mut v: Vec<SRow> = Vec::new();
            if st.hist.is_empty() {
                v.push(note("No notifications yet"));
            } else {
                v.push(h(&format!("Last {} notifications", st.hist.len())));
                for it in st.hist.iter() {
                    let when = format!("{} · {}", it.app, it.time);
                    let g = glyph(ui, it.app_id.as_str());
                    v.push(row(3, "", it.text.as_str(), &when, g, false, 0.0));
                }
                v.push(act("act:clear_nothist", "Clear notification history", "Removes the saved history; current notifications stay in the shade", i.get_trash_f()));
            }
            ("Notification history".into(), v)
        }
        "privacy" => {
            let mut v: Vec<SRow> = Vec::new();
            let apps: Vec<(String, String)> = catalog()
                .into_iter()
                .filter(|(_, _, android, _)| !*android)
                .map(|(id, name, _, _)| (id, name))
                .collect();
            let perms: [(&str, &str, &str); 3] = [
                ("cam", "Camera", "Take photos and record video"),
                ("mic", "Microphone", "Record sound"),
                ("loc", "Location", "Use GPS and Wi-Fi location"),
            ];
            for (pk, title, hint) in perms {
                let list: Vec<&(String, String)> = apps.iter().filter(|(id, _)| crate::perms::of(id).iter().any(|p| p.0 == pk)).collect();
                v.push(h(title));
                if list.is_empty() {
                    v.push(note("No app asks for this permission"));
                }
                for (id, name) in list {
                    let on = crate::perms::allowed(id, pk);
                    v.push(sw(&format!("pm:{pk}:{id}"), name, if on { hint } else { "Blocked" }, on));
                }
            }
            v.push(h("Notifications"));
            for (id, name, _) in crate::controller::SYSTEM_APPS.iter().filter(|a| !crate::controller::removed(a.0)) {
                let on = !crate::controller::notif_off(st, id);
                v.push(sw(&format!("pm:notif:{id}"), name, if on { "Shown in the shade and on the lock screen" } else { "Blocked" }, on));
            }
            v.push(note("Switches here are the same as each app's options and the Location page. Android apps are managed inside Android."));
            ("Privacy & app permissions".into(), v)
        }
        "applock" => {
            let mut v: Vec<SRow> = Vec::new();
            if lock_type(st) == 0 {
                v.push(note("Set a screen PIN or pattern first in Security & privacy > Lock screen. App Lock uses that same code."));
            } else {
                v.push(note(&format!("Apps below ask for your {} before opening. The code is the same as the lock screen.", lock_label(st))));
                let list = st.store.data.prefs.get("applock").cloned().unwrap_or_default();
                v.push(h("Apps"));
                for (id, name, _android, _) in catalog().into_iter().filter(|(_, _, android, _)| !*android) {
                    let on = list.split(',').any(|x| x == id.as_str());
                    v.push(sw(&format!("al:{id}"), &name, if on { "Asks for the screen lock" } else { "Opens normally" }, on));
                }
            }
            ("App Lock".into(), v)
        }
        "backup" => ("Backup & restore".into(), vec![
            h("Cheip OS settings"),
            act("act:backup_export", "Export settings", "Save a backup file in ~/Downloads", i.get_download()),
            act("act:backup_import", "Import newest backup", "Restore settings from the newest cheip-backup-*.json in ~/Downloads", i.get_backup_f()),
            note("Backups contain your preferences only. They never include saved passwords, the screen lock PIN or pattern, the password vault, secret keys, API tokens or the clipboard."),
            note("Messages, notes, contacts, call logs, alarms and files are not part of this backup. Keep the backup file somewhere safe."),
        ]),
        "blocklist" => {
            let mut v: Vec<SRow> = vec![
                act("act:bl_add", "Block a number", "Calls are rejected and messages from it are dropped", i.get_plus_f()),
            ];
            let list = st.store.data.prefs.get("blocklist").cloned().unwrap_or_default();
            let nums: Vec<&str> = list.split(',').filter(|x| !x.trim().is_empty()).collect();
            if nums.is_empty() {
                v.push(note("No blocked numbers"));
            } else {
                v.push(h("Blocked numbers"));
                for n in nums {
                    v.push(act(&format!("bl:{n}"), n, "Tap to unblock", i.get_close()));
                }
            }
            v.push(note("Blocking matches the exact number or the same last 7 digits, so a number with or without the country code is caught."));
            ("Call & SMS blocklist".into(), v)
        }
        "storage_clean" => ("Clean old Downloads".into(), vec![
            h("Downloads cleanup"),
            note("Removes regular files in ~/Downloads that have not been changed for more than 30 days. Recently used files and folders are kept."),
            act("act:old_clean", "Remove files older than 30 days", "Frees space in ~/Downloads; the number of files and freed size are reported", i.get_trash_f()),
            note("Only your home Downloads folder is cleaned. Files on a microSD card are never touched."),
        ]),
        "sdcard" => {
            let mut v: Vec<SRow> = Vec::new();
            if let Some(m) = sys::sd_mount() {
                let usage = crate::files::disk_usage(&m)
                    .map(|(u, t)| format!("{} used of {}", crate::files::human_size(u), crate::files::human_size(t)))
                    .unwrap_or_else(|| "Capacity not reported".into());
                v.push(h("microSD card"));
                v.push(val("", "Mounted at", &m.display().to_string()));
                v.push(val("", "Storage", &usage));
                v.push(act("act:sd_speed", "Read/write speed check", "Writes and reads a 16 MB test file on the card, then deletes it", i.get_sync_f()));
                v.push(sw("p:sd_default", "Save Camera photos & Downloads to microSD", "Stored in <card>/Cheip", pb(st, "sd_default", false)));
                v.push(note("The card must be inserted and mounted before you open this page. Removing the card while the tablet is on can interrupt writes."));
            } else {
                v.push(note("No microSD card is mounted"));
            }
            ("microSD card".into(), v)
        }
        "guest" => {
            let mut v: Vec<SRow> = vec![
                sw("p:guest_mode", "Guest / Kids profile", "Hides chosen apps from home, search and the dock. It is a convenience filter, not a security boundary", pb(st, "guest_on", false)),
                val("opt:guest_limit", "Session time limit", &opt(st, "guest_limit")),
                note("When the time limit is reached the tablet locks and the profile turns off. No second user account or extra background service is created."),
                h("Hidden apps"),
            ];
            let hide = st.store.data.prefs.get("guest_hide").cloned().unwrap_or_default();
            for (id, name, _android, _) in catalog().into_iter().filter(|(_, _, android, _)| !*android) {
                let on = hide.split(',').any(|x| x == id.as_str());
                v.push(sw(&format!("gh:{id}"), &name, if on { "Hidden in Guest / Kids profile" } else { "Visible" }, on));
            }
            ("Guest / Kids profile".into(), v)
        }
        _ => (page.to_string(), vec![]),
    }
}

/// Mostra in cima alla pila la pagina giusta (a mano o generica)
// ---------- Settings > Storage: what uses the space ----------

/// One kind of data on the disk: (kind, label, bytes, detail)
struct UsageItem(&'static str, &'static str, u64, String);

struct Usage {
    used: u64,
    total: u64,
    items: Vec<UsageItem>,
}

fn plural_apps(n: usize) -> String {
    format!("{n} {}", if n == 1 { "app" } else { "apps" })
}

/// Slow (walks the home, asks the helper and apk): only on a thread
fn compute_usage() -> Usage {
    use crate::files;
    let home = files::home_of_uid(10000).unwrap_or_else(files::home);
    let (used, total) = files::disk_usage(&home).or_else(|| files::disk_usage(std::path::Path::new("/"))).unwrap_or((0, 0));
    let mut items = Vec::new();

    // Android apps: APK, data and media per app, from the helper
    let names: std::collections::HashMap<String, String> = sys::android_apps().into_iter().map(|(p, n, _)| (p, n)).collect();
    let apps: Vec<(String, u64)> = sys::helper_out(&["android", "du"])
        .map(|o| files::parse_du_lines(&o))
        .unwrap_or_default()
        .into_iter()
        .filter(|(p, _)| !sys::is_android_system_app(p))
        .collect();
    let android: u64 = apps.iter().map(|a| a.1).sum();
    let detail = match apps.first() {
        Some((p, b)) => format!("{}, the largest is {} ({})", plural_apps(apps.len()), names.get(p).cloned().unwrap_or_else(|| p.clone()), files::human_size(*b)),
        None => "No Android apps installed".into(),
    };
    items.push(UsageItem("android", "Android apps", android, detail));

    // Linux apps: their installed size as apk knows it
    let pkgs = crate::linux_apps::installed_pkgs();
    let linux = if pkgs.is_empty() {
        0
    } else {
        std::process::Command::new("apk")
            .args(["info", "-s"])
            .args(pkgs.iter().map(|(p, _)| p.as_str()))
            .output()
            .map(|o| files::parse_apk_sizes(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or(0)
    };
    let detail = if pkgs.is_empty() { "No Linux apps installed".to_string() } else { pkgs.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", ") };
    items.push(UsageItem("linux", "Linux apps", linux, detail));

    let hu = files::home_usage(&home);
    items.push(UsageItem("media", "Photos and videos", hu.media, "Pictures, camera and videos".into()));
    items.push(UsageItem("music", "Music", hu.music, "Songs and recordings".into()));
    items.push(UsageItem("docs", "Documents", hu.docs, "Documents and other files".into()));
    items.push(UsageItem("downloads", "Downloads", hu.downloads, "The Downloads folder".into()));
    let images = files::dir_size(std::path::Path::new("/var/lib/waydroid/images"));
    items.push(UsageItem("images", "Android system", images, "The Android system images".into()));

    // the rest of what is used: Cheip OS itself, caches, app data
    let known: u64 = items.iter().map(|i| i.2).sum();
    items.push(UsageItem("system", "System", used.saturating_sub(known), "Cheip OS, caches and app settings".into()));
    Usage { used, total, items }
}

fn demo_usage() -> Usage {
    const M: u64 = 1024 * 1024;
    let items = vec![
        UsageItem("android", "Android apps", 1240 * M, "6 apps, the largest is WhatsApp (412.0 MB)".into()),
        UsageItem("linux", "Linux apps", 96 * M, "Foot, Mousepad".into()),
        UsageItem("media", "Photos and videos", 702 * M, "Pictures, camera and videos".into()),
        UsageItem("music", "Music", 184 * M, "Songs and recordings".into()),
        UsageItem("docs", "Documents", 21 * M, "Documents and other files".into()),
        UsageItem("downloads", "Downloads", 58 * M, "The Downloads folder".into()),
        UsageItem("images", "Android system", 880 * M, "The Android system images".into()),
        UsageItem("system", "System", 1129 * M, "Cheip OS, caches and app settings".into()),
    ];
    Usage { used: items.iter().map(|i| i.2).sum(), total: 6010 * M, items }
}

fn push_storage(ui: &AppWindow, mut u: Usage) {
    use crate::files::human_size;
    let g = ui.global::<Settings>();
    let ic = ui.global::<Icons>();
    let total = u.total.max(1) as f32;
    // biggest first; System stays last, it is what is left
    u.items.sort_by(|a, b| (a.0 == "system").cmp(&(b.0 == "system")).then(b.2.cmp(&a.2)));
    let mut start = 0.0f32;
    let rows: Vec<StorageRow> = u
        .items
        .iter()
        .map(|i| {
            let frac = i.2 as f32 / total;
            let (icon, hue) = match i.0 {
                "android" => (ic.get_android_f(), 0),
                "linux" => (ic.get_apps_f(), 1),
                "media" => (ic.get_picture_f(), 2),
                "music" => (ic.get_music_f(), 3),
                "docs" => (ic.get_doc_f(), 4),
                "downloads" => (ic.get_download_f(), 5),
                "images" => (ic.get_disk_f(), 6),
                _ => (ic.get_phone_device_f(), 7),
            };
            let r = StorageRow { label: i.1.into(), size: human_size(i.2).into(), detail: i.3.clone().into(), frac, start, icon, hue };
            start += frac;
            r
        })
        .collect();
    g.set_storage_top(rows.iter().map(|r| r.frac).fold(0.0, f32::max));
    g.set_storage_rows(model(rows));
    if u.total > 0 {
        g.set_storage_used(human_size(u.used).into());
        g.set_storage_total(human_size(u.total).into());
        g.set_storage_ratio(u.used as f32 / total);
        g.set_storage_free(format!("{} free", human_size(u.total.saturating_sub(u.used))).into());
    }
    g.set_storage_busy(false);
}

/// Opens with the Storage page: the wheel turns while a thread measures
pub fn storage_scan(ui: &AppWindow, st: &State) {
    let g = ui.global::<Settings>();
    if g.get_storage_busy() {
        return;
    }
    if !st.live {
        push_storage(ui, demo_usage());
        return;
    }
    g.set_storage_busy(true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let u = compute_usage();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                push_storage(&ui, u);
            }
        });
    });
}

thread_local! {
    static REPORT: std::cell::RefCell<sys::DeviceInfo> = Default::default();
    static READING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn read_report(ui: &AppWindow) {
    if READING.with(|b| b.replace(true)) { return; }
    let weak = ui.as_weak();
    let hz = if cfg!(feature = "device") { panel_hz() } else { 0 };
    let apply = move |report| {
        READING.with(|b| b.set(false));
        REPORT.with(|r| *r.borrow_mut() = report);
        if STACK.with(|s| s.borrow().last().is_some_and(|p| p == "devinfo")) {
            if let Some(ui) = weak.upgrade() {
                if let Some(st) = shared() {
                    if let Ok(s) = st.try_borrow() {
                        ui.global::<Settings>().set_rows(model(build(&ui, &s, "devinfo").1));
                    }
                }
            }
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        let report = sys::collect_device_info(hz);
        let _ = slint::invoke_from_event_loop(move || apply(report));
    });
    #[cfg(target_arch = "wasm32")]
    slint::Timer::single_shot(std::time::Duration::ZERO, move || apply(sys::collect_device_info(hz)));
}

/// Redraw one generated page without touching the page stack (safe from
/// background loaders: never calls show(), so it cannot loop)
fn rebuild_if_page(ui: &AppWindow, page: &str) {
    let open = crate::controller::ui_handle().map(|u| {
        u.global::<Shell>().get_app_open()
            && u.global::<Shell>().get_app_id() == "settings"
            && u.global::<Settings>().get_page() == "gen"
            && STACK.with(|s| s.borrow().last().is_some_and(|p| p == page))
    }).unwrap_or(false);
    if !open {
        return;
    }
    if let Some(st) = shared() {
        if let Ok(s) = st.try_borrow() {
            let (title, rows) = build(ui, &s, page);
            let g = ui.global::<Settings>();
            g.set_title(crate::system::dev_text(&crate::i18n::tr(&title)).into());
            g.set_rows(model(rows));
        }
    }
}

fn open_prompt(ui: &AppWindow, key: &str, title: &str, text: &str, hint: &str, secret: bool) {
    let g = ui.global::<Settings>();
    g.set_prompt_key(key.into());
    g.set_prompt_title(crate::i18n::tr(title).into());
    g.set_prompt_text(text.into());
    g.set_prompt_hint(crate::i18n::tr(hint).into());
    g.set_prompt_secret(secret);
    g.set_prompt_open(true);
}

fn apply_apn(ui: &AppWindow, apn: crate::radios::Apn) {
    let live = shared().map(|st| st.borrow().live).unwrap_or(false);
    MOBILE.with(|m| {
        if let Some(i) = m.borrow_mut().as_mut() {
            i.apn = apn.clone();
        }
    });
    let a = apn;
    busy_then("act:apn", move || {
        if !live {
            return Some("APN saved (demo)".into());
        }
        match crate::radios::set_apn(&a) {
            Ok(()) => Some("APN saved".into()),
            Err(e) => Some(format!("APN not saved: {}", first_line(&e))),
        }
    });
}

fn register_carrier(ui: &AppWindow, s: &mut State, code: &str) {
    let _ = ui;
    let live = s.live;
    if code.is_empty() {
        s.store.data.prefs.remove("manual_plmn");
    } else {
        s.store.data.prefs.insert("manual_plmn".into(), code.to_string());
    }
    s.store.save();
    let c = code.to_string();
    busy_then("act:scan", move || {
        if !live {
            return Some(if c.is_empty() { "Automatic carrier selection (demo)".into() } else { format!("Selected carrier {c} (demo)") });
        }
        match crate::modem::register_network(&c) {
            Ok(()) => Some(if c.is_empty() { "Carrier selection: automatic".into() } else { format!("Registered on carrier {c}") }),
            Err(e) => Some(format!("Carrier selection failed: {}", first_line(&e))),
        }
    });
}

fn load_mobile(ui: &AppWindow, st: &State) {
    if !st.live || MOBILE_BUSY.with(|b| b.replace(true)) {
        return;
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let status = crate::modem::status();
        let details = crate::modem::details(&status);
        let modes_raw = crate::modem::current_modes();
        let modes: Vec<String> = modes_raw.split('|').filter(|s| !s.is_empty()).map(String::from).collect();
        let roaming = crate::radios::roaming_allow();
        let apn = crate::radios::apn_get();
        let (rx, tx) = crate::radios::data_counters();
        let info = MobileInfo { details, modes, roaming, apn, rx, tx };
        let _ = slint::invoke_from_event_loop(move || {
            MOBILE_BUSY.with(|b| b.set(false));
            MOBILE_MODES.with(|m| *m.borrow_mut() = info.modes.clone());
            MOBILE.with(|m| *m.borrow_mut() = Some(info));
            if let Some(ui) = weak.upgrade() {
                rebuild_if_page(&ui, "mobile");
            }
        });
    });
}

fn load_procs(ui: &AppWindow, st: &State) {
    let _ = st;
    if PROCS_BUSY.with(|b| b.replace(true)) {
        return;
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let me = std::process::id() as i32;
        let uid_me = own_uid();
        let page_size = 4096u64;
        let mut list: Vec<(i32, String, u64, bool)> = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/proc") {
            for e in rd.flatten() {
                let fname = e.file_name();
                let name = fname.to_string_lossy();
                let Ok(pid) = name.parse::<i32>() else { continue };
                let Ok(status) = std::fs::read_to_string(e.path().join("status")) else { continue };
                let field = |k: &str| status.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().to_string());
                let comm = field("Name:").unwrap_or_else(|| format!("pid {pid}"));
                let uid: u32 = field("Uid:").and_then(|v| v.split_whitespace().next().and_then(|x| x.parse().ok())).unwrap_or(u32::MAX);
                let rss_pages: u64 = std::fs::read_to_string(e.path().join("statm")).ok().and_then(|s| s.split_whitespace().nth(1).and_then(|v| v.parse().ok())).unwrap_or(0);
                let rss = rss_pages.saturating_mul(page_size);
                let killable = uid_me != u32::MAX && uid == uid_me && pid > 1 && pid != me;
                list.push((pid, comm, rss, killable));
            }
        }
        list.sort_by(|a, b| b.2.cmp(&a.2));
        list.truncate(80);
        let _ = slint::invoke_from_event_loop(move || {
            PROCS.with(|p| *p.borrow_mut() = list);
            PROCS_BUSY.with(|b| b.set(false));
            if let Some(ui) = weak.upgrade() {
                rebuild_if_page(&ui, "procs");
            }
        });
    });
}

fn load_printing(ui: &AppWindow, st: &State) {
    if !st.live || PRINT_BUSY.with(|b| b.replace(true)) {
        return;
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let on = sys::helper_out(&["cups", "status"]).map(|s| s.trim() == "on").unwrap_or(false);
        let mut printers: Vec<(String, String)> = Vec::new();
        let mut jobs: Vec<(String, String)> = Vec::new();
        if on {
            if let Some(out) = sys::helper_out(&["cups", "list"]) {
                for l in out.lines() {
                    if let Some((n, s)) = l.split_once('|') {
                        if !n.trim().is_empty() {
                            printers.push((n.trim().to_string(), s.trim().to_string()));
                        }
                    }
                }
            }
            if let Some(out) = sys::helper_out(&["cups", "jobs"]) {
                for l in out.lines() {
                    if let Some((id, rest)) = l.split_once('|') {
                        if !id.trim().is_empty() {
                            jobs.push((id.trim().to_string(), rest.trim().to_string()));
                        }
                    }
                }
            }
        }
        let _ = slint::invoke_from_event_loop(move || {
            CUPS_ON.with(|c| c.set(on));
            PRINTERS.with(|p| *p.borrow_mut() = printers);
            JOBS.with(|j| *j.borrow_mut() = jobs);
            PRINT_BUSY.with(|b| b.set(false));
            if let Some(ui) = weak.upgrade() {
                rebuild_if_page(&ui, "printing");
            }
        });
    });
}

fn load_sounds(ui: &AppWindow, _st: &State) {
    if SOUNDS_LOADED.with(|s| s.get()) != 0 {
        return;
    }
    SOUNDS_LOADED.with(|s| s.set(1));
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut files: Vec<String> = Vec::new();
        let home = crate::files::home();
        let dirs = [home.join(".local/share/cheip/sounds"), home.join("Music"), home.join("Downloads")];
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            let mut here: Vec<String> = Vec::new();
            for e in rd.flatten() {
                let p = e.path();
                if !p.is_file() {
                    continue;
                }
                let ext = p.extension().and_then(|x| x.to_str()).map(|x| x.to_ascii_lowercase()).unwrap_or_default();
                if crate::feedback::CUSTOM_EXTS.contains(&ext.as_str()) {
                    if let Some(s) = p.to_str() {
                        here.push(s.to_string());
                    }
                }
            }
            here.sort();
            files.extend(here);
        }
        files.truncate(60);
        let _ = slint::invoke_from_event_loop(move || {
            SOUND_FILES.with(|f| *f.borrow_mut() = files);
            SOUNDS_LOADED.with(|s| s.set(2));
            if let Some(ui) = weak.upgrade() {
                rebuild_if_page(&ui, "ringtone");
                rebuild_if_page(&ui, "notifsound");
            }
        });
    });
}

fn show(ui: &AppWindow, st: &State) {
    let top = STACK.with(|s| s.borrow().last().cloned());
    let g = ui.global::<Settings>();
    g.set_auto_theme_label(opt(st, "auto_theme").into());
    g.set_auto_wall_label(opt(st, "auto_wall").into());
    match top {
        None => g.set_page("".into()),
        Some(p) if CUSTOM.contains(&p.as_str()) => {
            g.set_page(p.clone().into());
            if !st.live && p == "storage" {
                storage_scan(ui, st);
            }
            if st.live {
                match p.as_str() {
                    "wifi" => scan(ui, None),
                    "storage" => storage_scan(ui, st),
                    "style" => crate::ctl_style::refresh_photos(ui),
                    _ => {}
                }
            } else if p == "style" {
                crate::ctl_style::refresh_photos(ui);
            }
        }
        Some(p) => {
            if st.live && p == "devices" && BT.with(|b| b.borrow().is_empty()) && st.toggle_on("bt") {
                bt_job(ui, || None);
            }
            if p == "devinfo" { read_report(ui); }
            match p.as_str() {
                "mobile" => load_mobile(ui, st),
                "procs" => load_procs(ui, st),
                "printing" => load_printing(ui, st),
                "ringtone" | "notifsound" => load_sounds(ui, st),
                _ => {}
            }
            let (title, rows) = build(ui, st, &p);
            g.set_title(crate::system::dev_text(&crate::i18n::tr(&title)).into());
            g.set_rows(model(rows));
            g.set_page("gen".into());
        }
    }
}

/// Clears the transient Settings UI state: open sheets, search, and with
/// `stack` the page stack too so nothing stale stays behind
fn wipe(ui: &AppWindow, stack: bool) {
    hide_wifi_private(ui);
    let g = ui.global::<Settings>();
    g.set_choice_open(false);
    g.set_name_open(false);
    g.set_prompt_open(false);
    g.set_lock_setup_open(false);
    g.set_lock_verify(false);
    g.set_query("".into());
    g.set_hits(crate::controller::model(Vec::<SRow>::new()));
    if stack {
        STACK.with(|k| k.borrow_mut().clear());
        ERASE_ARMED.with(|e| e.set(false));
        g.set_page("".into());
    }
}

/// Puts Settings back to closed and clean: called when the app closes or is
/// reopened so it never lands on a stale page or sheet
pub fn closed(ui: &AppWindow) {
    wipe(ui, true);
    ui.global::<Sys>().set_standby_sheet(false);
}

/// Redraws the open page from a handler that already holds the state
pub fn reshow(ui: &AppWindow, st: &State) {
    show(ui, st);
}

pub fn refresh_network(ui: &AppWindow, st: &State) {
    if page_open("gen") && STACK.with(|s| s.borrow().last().is_some_and(|p| p == "network")) {
        show(ui, st);
    }
}

pub fn refresh(ui: &AppWindow) {
    if let Some(st) = shared() {
        if let Ok(s) = st.try_borrow() {
            show(ui, &s);
        }
    }
}

/// Apre una pagina dall'esterno (per esempio Info app)
pub fn push_page(ui: &AppWindow, st: &State, page: &str) {
    wipe(ui, false);
    SOUNDS_LOADED.with(|s| s.set(0));
    STACK.with(|s| s.borrow_mut().push(page.to_string()));
    show(ui, st);
}

/// Pages made of generated rows: their rows are searched one by one
const GEN_PAGES: [&str; 28] = ["network", "devices", "apps", "notifications", "display", "nightlight", "security", "lockscreen", "location", "system", "gestures", "datetime", "reset", "developer", "about", "procs", "printing", "mobile", "ringtone", "notifsound", "nothist", "privacy", "applock", "backup", "blocklist", "storage_clean", "sdcard", "guest"];
/// Hand-made pages: searched by title and these words
const CUSTOM_INDEX: [(&str, &str, &str); 12] = [
    ("devinfo", "Device Info", "soc cpu gpu ram panel camera sensors kernel bootloader battery voltage health cycles temperature fingerprint"),
    ("wifi", "Wi-Fi", "internet wireless network password connect"),
    ("sound", "Sound & vibration", "volume ringtone ringer vibrate vibration silent mute sounds"),
    ("battery", "Battery", "charge charging level power percentage saver"),
    ("storage", "Storage", "disk space files memory free"),
    ("android", "Android apps", "waydroid android apk"),
    ("update", "System update", "ota version update upgrade"),
    ("style", "Wallpaper & home", "labels names widget home theme dark light colors colour icons wallpaper grid background gallery photo"),
    ("display", "Display & touch", "brightness adaptive screen timeout navigation buttons gestures sleep wake double tap rotate rotation night frame rate fps refresh hz smooth edge panel hud"),
    ("aod", "Always-On Display", "aod always on display clock style analog stacked neon color media standby pocket bedtime"),
    ("datetime", "Date & time", "clock time zone date hour"),
    ("keyboard", "Keyboard", "typing vibration popup keys input telex vni language"),
];

fn search(ui: &AppWindow, st: &State, q: &str) -> Vec<SRow> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let i = ui.global::<Icons>();
    let has = |s: &str| s.to_lowercase().contains(&q);
    let mut out: Vec<SRow> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (page, title, words) in CUSTOM_INDEX {
        if has(title) || words.split(' ').any(|w| w.starts_with(&q) || has(w)) {
            if seen.insert(title.to_string()) {
                out.push(nav(&format!("nav:{page}"), title, "Settings", i.get_search()));
            }
        }
    }
    for page in GEN_PAGES {
        let (ptitle, rows) = build(ui, st, page);
        if has(&ptitle) && seen.insert(ptitle.clone()) {
            out.push(nav(&format!("nav:{page}"), &ptitle, "Settings", i.get_search()));
        }
        for r in rows.iter().filter(|r| r.kind != 0 && !r.title.is_empty()) {
            if (has(&r.title) || has(&r.subtitle)) && seen.insert(format!("{page}/{}", r.title)) {
                // A sub page link opens that page, anything else opens the page holding it
                let key = if r.key.starts_with("nav:") { r.key.to_string() } else { format!("nav:{page}") };
                out.push(nav(&key, &r.title, &ptitle, i.get_search()));
            }
        }
        if out.len() >= 30 {
            break;
        }
    }
    out.truncate(30);
    out
}

/// Jump to a page from code that may already hold the shared state (no
/// callback: invoking open_page there borrowed the state twice and the shell
/// crashed on opening Settings in 0.4.88). Only for "" and custom pages
pub fn go(ui: &AppWindow, page: &str) {
    closed(ui);
    STACK.with(|k| *k.borrow_mut() = if page.is_empty() { vec![] } else { vec![page.to_string()] });
    ui.global::<Settings>().set_page(page.into());
}

fn perm_row(key: &str, label: &str, hint: &str, on: bool) -> crate::OptRow {
    crate::OptRow { key: key.into(), label: label.into(), hint: hint.into(), kind: 0, on, choices: slint::ModelRc::default(), sel: 0 }
}

/// What an Android app can be given, as Android names it to people
const ANDROID_PERMS: [(&str, &str); 8] = [
    ("cam", "Camera"),
    ("mic", "Microphone"),
    ("loc", "Location"),
    ("contacts", "Contacts"),
    ("files", "Photos and files"),
    ("notif", "Notifications"),
    ("phone", "Phone"),
    ("sms", "SMS"),
];

/// The permissions of the app on the App info page. A Linux app: camera,
/// microphone and network, kept by the sandbox it starts in. An Android
/// app: what it asks for, read from Android (which has to be running) and
/// switched there
fn app_perms(ui: &AppWindow, id: &str, android: bool) {
    let set = ui.global::<Settings>();
    if !android {
        let rows: Vec<crate::OptRow> = crate::perms::of(id).into_iter().map(|(k, name, hint)| perm_row(k, name, hint, crate::perms::allowed(id, k))).collect();
        set.set_info_perm_note(if rows.is_empty() { "" } else { "A change counts the next time the app starts" }.into());
        set.set_info_perms(slint::ModelRc::new(slint::VecModel::from(rows)));
        return;
    }
    set.set_info_perms(slint::ModelRc::default());
    #[cfg(feature = "native")]
    {
        if !crate::system::android_booted() {
            set.set_info_perm_note(crate::i18n::tr("Start Android (open any Android app) to see and change what this app may use").into());
            return;
        }
        set.set_info_perm_note(crate::i18n::tr("Reading from Android…").into());
        let pkg = id.to_string();
        std::thread::spawn(move || {
            let out = std::process::Command::new("doas").args(["-n", "/usr/libexec/cheip/cheip-helper", "android", "perms", &pkg]).output();
            let text = out.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).to_string());
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = crate::controller::ui_handle() else { return };
                let set = ui.global::<Settings>();
                // the page may show another app by now
                if set.get_info_id().as_str() != pkg {
                    return;
                }
                let Some(text) = text else {
                    set.set_info_perm_note(crate::i18n::tr("Android did not answer. Open the app once and come back").into());
                    return;
                };
                let has = |w: &str, k: &str| text.lines().any(|l| l.trim() == format!("{w} {k}"));
                let rows: Vec<crate::OptRow> = ANDROID_PERMS.iter().filter(|(k, _)| has("req", k)).map(|(k, name)| perm_row(k, name, "", has("on", k))).collect();
                set.set_info_perm_note(if rows.is_empty() { "This app asks for nothing" } else { "Network cannot be switched for one Android app" }.into());
                set.set_info_perms(slint::ModelRc::new(slint::VecModel::from(rows)));
            });
        });
    }
    #[cfg(not(feature = "native"))]
    set.set_info_perm_note("".into());
}

/// The name this device goes by: About, Bluetooth, the network
pub fn device_name(st: &State) -> String {
    st.store.data.prefs.get("devname").cloned().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| crate::system::dev_text("Cheip phone"))
}

/// Letters, digits, spaces and . _ - only, 30 at most: what a hostname and
/// a Bluetooth name both take (the helper checks it again)
fn clean_name(t: &str) -> String {
    let s: String = t.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-')).take(30).collect();
    s.trim().to_string()
}

pub fn wire(ui: &AppWindow, st: &Shared) {
    // the language chosen in Settings > System > Language
    if let Ok(s) = st.try_borrow() {
        if let Some(l) = s.store.data.prefs.get("lang") {
            crate::i18n::set(l);
        }
    }
    ui.global::<Settings>().on_info_perm(|key, on| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let set = ui.global::<Settings>();
        let id = set.get_info_id().to_string();
        let android = set.get_info_android();
        if !android {
            crate::perms::set(&id, key.as_str(), on);
            app_perms(&ui, &id, false);
            return;
        }
        #[cfg(feature = "native")]
        {
            let key = key.to_string();
            std::thread::spawn(move || {
                let ok = crate::system::helper(&["android", "perm", &id, &key, if on { "on" } else { "off" }]);
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(ui) = crate::controller::ui_handle() else { return };
                    if !ok {
                        toast(&ui, "Android did not change it");
                    }
                    if ui.global::<Settings>().get_info_id().as_str() == id {
                        app_perms(&ui, &id, true);
                    }
                });
            });
        }
    });
    ui.global::<Settings>().on_name_done({
        let w = ui.as_weak();
        move |t| {
            let Some(ui) = w.upgrade() else { return };
            let Some(st) = shared() else { return };
            let name = clean_name(&t);
            if name.is_empty() {
                toast(&ui, "Letters and numbers only");
                return;
            }
            ui.global::<Settings>().set_name_open(false);
            let live = {
                let Ok(mut s) = st.try_borrow_mut() else { return };
                s.store.data.prefs.insert("devname".into(), name.clone());
                s.store.save();
                s.live
            };
            if live {
                let n = name.clone();
                std::thread::spawn(move || {
                    crate::system::helper(&["devname", &n]);
                });
            }
            refresh(&ui);
            toast(&ui, &format!("This device is now {name}"));
        }
    });
    ui.global::<Settings>().on_prompt_done({
        let w = ui.as_weak();
        move |t| {
            let Some(ui) = w.upgrade() else { return };
            let g = ui.global::<Settings>();
            let key = g.get_prompt_key().to_string();
            g.set_prompt_open(false);
            g.set_prompt_text("".into());
            g.set_prompt_key("".into());
            let val = t.trim().to_string();
            let Some(st) = shared() else { return };
            let live = st.borrow().live;
            match key.as_str() {
                "apn:name" => {
                    if val.is_empty() || val.len() > 100 || !val.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) {
                        toast(&ui, "Invalid APN name (letters, digits, . _ - only)");
                        return;
                    }
                    let mut apn = MOBILE.with(|m| m.borrow().as_ref().map(|i| i.apn.clone())).unwrap_or_else(crate::radios::apn_get);
                    apn.apn = val.clone();
                    apply_apn(&ui, apn);
                }
                "apn:user" => {
                    let mut apn = MOBILE.with(|m| m.borrow().as_ref().map(|i| i.apn.clone())).unwrap_or_else(crate::radios::apn_get);
                    apn.username = val.clone();
                    apply_apn(&ui, apn);
                }
                "apn:pass" => {
                    let mut apn = MOBILE.with(|m| m.borrow().as_ref().map(|i| i.apn.clone())).unwrap_or_else(crate::radios::apn_get);
                    apn.password = val.clone();
                    apply_apn(&ui, apn);
                }
                "pin:enable" | "pin:disable" => {
                    let enable = key == "pin:enable";
                    busy_then("act:pin", move || {
                        if !live {
                            return Some("SIM PIN changed (demo)".into());
                        }
                        let sim = crate::modem::status().sim;
                        match crate::modem::set_pin_enabled(&sim, &val, enable) {
                            Ok(()) => Some(if enable { "SIM PIN enabled: asked at every boot".into() } else { "SIM PIN disabled".into() }),
                            Err(e) => Some(format!("SIM PIN not changed: {}", first_line(&e))),
                        }
                    });
                }
                "pin:change_old" => {
                    if val.is_empty() || !val.chars().all(|c| c.is_ascii_digit()) {
                        toast(&ui, "Enter your current SIM PIN");
                        return;
                    }
                    PIN_OLD.with(|p| *p.borrow_mut() = val);
                    // reopen after a frame so the field is fresh and empty
                    let w2 = ui.as_weak();
                    slint::Timer::single_shot(std::time::Duration::from_millis(90), move || {
                        if let Some(ui) = w2.upgrade() {
                            open_prompt(&ui, "pin:change_new", "New SIM PIN", "", "New PIN, 4 to 8 digits", true);
                        }
                    });
                }
                "pin:change_new" => {
                    let old = PIN_OLD.with(|p| p.borrow().clone());
                    PIN_OLD.with(|p| p.borrow_mut().clear());
                    busy_then("act:pin", move || {
                        if !live {
                            return Some("SIM PIN changed (demo)".into());
                        }
                        let sim = crate::modem::status().sim;
                        match crate::modem::change_pin(&sim, &old, &val) {
                            Ok(()) => Some("SIM PIN changed".into()),
                            Err(e) => Some(format!("SIM PIN not changed: {}", first_line(&e))),
                        }
                    });
                }
                "cups:add" => {
                    if val.is_empty() {
                        return;
                    }
                    let uri = if val.starts_with("ipp://") || val.starts_with("ipps://") || val.starts_with("dnssd://") || val.starts_with("http://") || val.starts_with("https://") {
                        val.clone()
                    } else {
                        format!("ipp://{val}/ipp/print")
                    };
                    let base: String = val.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
                    let name: String = format!("cheip_{}", base.trim_matches('_')).chars().take(24).collect();
                    busy_then("act:cups_add", move || {
                        if !live {
                            return Some(format!("Printer added (demo): {name}"));
                        }
                        match sys::helper_out(&["cups", "add", &name, &uri]) {
                            Some(o) if o.trim().starts_with("ok|") => Some(format!("Added printer {name}")),
                            Some(o) => Some(format!("Could not add printer: {}", first_line(&o))),
                            None => Some("Could not add printer: helper failed".into()),
                        }
                    });
                }
                "dns:host" => {
                    let host = val.trim().trim_end_matches('.').to_string();
                    let ok = !host.is_empty() && host.len() <= 253 && !host.starts_with('-') && !host.contains("..")
                        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
                    if !ok {
                        toast(&ui, "Invalid hostname: use letters, digits, dots and hyphens (e.g. dns.google)");
                        return;
                    }
                    if live {
                        let args: [&str; 3] = ["dns", "host", host.as_str()];
                        match sys::helper_try(&args) {
                            Ok(_) => {
                                if let Some(st) = shared() {
                                    let mut s = st.borrow_mut();
                                    s.store.data.prefs.insert("priv_dns".into(), format!("host:{host}"));
                                    s.store.save();
                                    show(&ui, &s);
                                }
                                toast(&ui, &format!("Private DNS: {host}"));
                            }
                            Err(e) => toast(&ui, &format!("Private DNS not changed: {}", first_line(&e))),
                        }
                    } else if let Some(st) = shared() {
                        let mut s = st.borrow_mut();
                        s.store.data.prefs.insert("priv_dns".into(), format!("host:{host}"));
                        s.store.save();
                        show(&ui, &s);
                        toast(&ui, &format!("Private DNS: {host} (demo)"));
                    }
                }
                "sched:time" => {
                    let time = val.trim().to_string();
                    let ok = time.len() == 5 && {
                        let b = time.as_bytes();
                        b[2] == b':'
                            && b[..2].iter().all(|c| c.is_ascii_digit())
                            && b[3..].iter().all(|c| c.is_ascii_digit())
                            && time[..2].parse::<u32>().map(|h| h < 24).unwrap_or(false)
                            && time[3..].parse::<u32>().map(|m| m < 60).unwrap_or(false)
                    };
                    if !ok {
                        toast(&ui, "Enter a time as HH:MM, 24-hour (for example 03:00)");
                        return;
                    }
                    if let Some(st) = shared() {
                        let mut s = st.borrow_mut();
                        s.store.data.prefs.insert("sched_time".into(), time.clone());
                        s.store.save();
                        show(&ui, &s);
                    }
                    toast(&ui, &format!("Scheduled time: {time}"));
                }
                "bl:num" => {
                    let raw = val.trim();
                    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
                    let valid_chars = raw.chars().all(|c| c.is_ascii_digit() || c == '+' || c == ' ' || c == '-' || c == '(' || c == ')');
                    if !valid_chars || digits.len() < 4 {
                        toast(&ui, "Enter a phone number with at least 4 digits");
                        return;
                    }
                    let norm = if raw.starts_with('+') { format!("+{digits}") } else { digits };
                    if let Some(st) = shared() {
                        let mut s = st.borrow_mut();
                        let cur = s.store.data.prefs.get("blocklist").cloned().unwrap_or_default();
                        if !cur.split(',').any(|x| x == norm) {
                            let next = if cur.trim().is_empty() { norm.clone() } else { format!("{cur},{norm}") };
                            s.store.data.prefs.insert("blocklist".into(), next);
                            s.store.save();
                        }
                        show(&ui, &s);
                    }
                    toast(&ui, &format!("Blocked: {norm}"));
                }
                _ => {}
            }
        }
    });
    ui.global::<Settings>().on_choice_picked({
        let w = ui.as_weak();
        move |k, i| {
            let Some(ui) = w.upgrade() else { return };
            let Some(st) = shared() else { return };
            let mut s = st.borrow_mut();
            let list = opt_list(&ui, &s, &k);
            if let Some(v) = list.get(i as usize) {
                opt_picked(&ui, &mut s, &k, v);
            }
            ui.global::<Settings>().set_choice_open(false);
            show(&ui, &s);
        }
    });
    let s = ui.global::<Settings>();
    apply_lock(ui, &st.borrow());
    apply_grid(ui, &st.borrow());
    #[cfg(feature = "native")]
    crate::vault::start();
    ui.global::<Sys>().on_lock_check(|code| {
        let ok = lock_check(code.as_str());
        // the PIN's length, learnt at the first right code (locks set before
        // 0.6.35): from then on the keypad unlocks at the last digit, no OK
        if ok && code.chars().all(|c| c.is_ascii_digit()) {
            if let Some(st) = shared() {
                if let Ok(mut st) = st.try_borrow_mut() {
                    if lock_type(&st) == 1 && !st.store.data.prefs.contains_key("lock_len") {
                        st.store.data.prefs.insert("lock_len".into(), code.chars().count().to_string());
                        st.store.save();
                        if let Some(ui) = crate::controller::ui_handle() {
                            ui.global::<Sys>().set_lock_len(code.chars().count() as i32);
                        }
                    }
                }
            }
        }
        ok
    });
    fn lock_check(code: &str) -> bool {
        let Some(st) = shared() else { return false };
        // The vault knows the code: its key opens with it and with nothing
        // else, and that also opens the saved passwords for this session
        #[cfg(feature = "native")]
        if crate::vault::has_pin() {
            return crate::vault::check_pin(code);
        }
        let Ok(mut st) = st.try_borrow_mut() else { return false };
        let kept = st.store.data.prefs.get("lock_hash").cloned();
        // the vault file is gone (storage cleaned by hand) while the lock
        // says it lives there: no code could ever be right. The phone opens,
        // the passwords it held are lost with it
        if kept.as_deref() == Some("vault") {
            eprintln!("lock: the vault is missing, the screen lock cannot be checked");
            return true;
        }
        let ok = kept.is_some_and(|h| h == lock_hash(code));
        // a lock from 0.6.34 or older (a plain hash of the code in the
        // preferences): moved into the vault at the first right code
        #[cfg(feature = "native")]
        if ok && crate::vault::unlocked() && crate::vault::set_pin(Some(code)) {
            st.store.data.prefs.insert("lock_hash".into(), "vault".into());
            st.store.save();
        }
        ok
    }
    s.on_lock_verified(with!(ui, st, |ui, s| {
        let kind = LOCK_NEXT.with(|n| n.get());
        lock_choose(&ui, &mut s, kind);
        show(&ui, &s);
    }));
    s.on_lock_set(with!(ui, st, |ui, s, kind, code| {
        s.store.data.prefs.insert("lock_type".into(), kind.to_string());
        // how many digits: the keypad unlocks as soon as the last one is typed
        if kind == 1 {
            s.store.data.prefs.insert("lock_len".into(), code.chars().count().to_string());
        } else {
            s.store.data.prefs.remove("lock_len");
        }
        // the code goes into the vault (it wraps the key of the saved
        // passwords); only where there is none, the old salted hash
        #[cfg(feature = "native")]
        let in_vault = crate::vault::unlocked() && crate::vault::set_pin(Some(code.as_str()));
        #[cfg(not(feature = "native"))]
        let in_vault = false;
        s.store.data.prefs.insert("lock_hash".into(), if in_vault { "vault".into() } else { lock_hash(code.as_str()) });
        s.store.save();
        apply_lock(&ui, &s);
        toast(&ui, if kind == 1 { "PIN set" } else { "Pattern set" });
        show(&ui, &s);
    }));
    s.on_search(with!(ui, st, |ui, s, q| {
        let hits = search(&ui, &s, &q);
        ui.global::<Settings>().set_hits(model(hits));
    }));
    s.set_timezone(if st.borrow().live { sys::timezone() } else { "Europe/Rome".into() }.into());
    // frame rate cap in the renderer, from the saved choice
    apply_frame_rate(ui, &st.borrow());
    // Auto-rotate on the Display page: only with a sensor that has a driver
    ui.global::<Sys>().set_has_accel(!st.borrow().live || hw().accel);

    s.on_storage_scan(with!(ui, st, |ui, s| {
        storage_scan(&ui, &s);
    }));
    s.on_open_page(with!(ui, st, |ui, s, page| {
        wipe(&ui, true);
        if !page.is_empty() {
            STACK.with(|k| k.borrow_mut().push(page.to_string()));
        }
        show(&ui, &s);
        if page.as_str() == "display" {
            apply_frame_rate(&ui, &s);
        }
        if page.as_str() == "battery" {
            // the app list fills in once the page has slid in, with a wheel
            // meanwhile, instead of jumping in at the next battery reading
            ui.global::<Sys>().set_bat_ready(false);
            let w = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(380), move || {
                if let Some(ui) = w.upgrade() {
                    crate::ctl_battery::push(&ui);
                }
            });
        }
    }));
    s.on_back(with!(ui, st, |ui, s| {
        let g = ui.global::<Settings>();
        hide_wifi_private(&ui);
        // Always dismiss open modal/choice sheets BEFORE navigating back a page!
        if g.get_choice_open() {
            g.set_choice_open(false);
            return;
        }
        if g.get_name_open() {
            g.set_name_open(false);
            return;
        }
        if g.get_prompt_open() {
            g.set_prompt_open(false);
            return;
        }
        if g.get_lock_setup_open() {
            g.set_lock_setup_open(false);
            return;
        }
        if g.get_lock_verify() {
            g.set_lock_verify(false);
            return;
        }
        STACK.with(|k| {
            k.borrow_mut().pop();
        });
        show(&ui, &s);
    }));
    s.on_row_clicked(with!(ui, st, |ui, s, key| {
        let key = key.to_string();
        if let Some(p) = key.strip_prefix("nav:") {
            push_page(&ui, &s, p);
        } else if let Some(m) = key.strip_prefix("loc:") {
            // Settings > Location: high accuracy (GPS + Wi-Fi) or GPS only
            if m == "high" || m == "device" {
                s.store.data.prefs.insert("loc_mode".into(), m.to_string());
                s.store.save();
                show(&ui, &s);
            }
        } else if let Some(i) = key.strip_prefix("fps:") {
            // Settings > Display > Frame rate (index into the choices shown)
            if let Some(f) = i.parse::<usize>().ok().and_then(|i| fps_options().get(i).copied()) {
                s.store.data.prefs.insert("frame_rate".into(), f.to_string());
                s.store.save();
                apply_frame_rate(&ui, &s);
            }
        } else if let Some(id) = key.strip_prefix("app:") {
            // a Cheip app: its own options and info page
            if crate::controller::SYSTEM_APPS.iter().any(|a| a.0 == id) {
                drop(s);
                crate::ctl_appopts::show(&ui, id);
                return;
            }
            let Some((_, name, android, _)) = catalog().into_iter().find(|(a, _, _, _)| a == id) else { return };
            let set = ui.global::<Settings>();
            set.set_info_id(id.into());
            set.set_info_name(name.into());
            set.set_info_android(android);
            set.set_info_kind((if android { "Android app" } else if id.starts_with("linux.") { "Linux app" } else { "System app" }).into());
            set.set_info_glyph(glyph(&ui, id));
            app_perms(&ui, id, android);
            push_page(&ui, &s, "appinfo");
        } else if let Some(k) = key.strip_prefix("opt:") {
            // a list to choose from, as a sheet (was: tap to cycle)
            let list = opt_list(&ui, &s, k);
            if !list.is_empty() {
                let cur = opt(&s, k);
                let g = ui.global::<Settings>();
                g.set_choice_key(k.into());
                g.set_choice_title(crate::i18n::tr(opt_title(k)).into());
                g.set_choice_cur(list.iter().position(|x| *x == cur).map(|p| p as i32).unwrap_or(-1));
                g.set_choice_items(slint::ModelRc::new(slint::VecModel::from(list.into_iter().map(slint::SharedString::from).collect::<Vec<_>>())));
                g.set_choice_open(true);
            }
        } else if key == "act:refresh_devinfo" {
            read_report(&ui);
        } else if key == "act:devname" {
            let g = ui.global::<Settings>();
            g.set_name_title(crate::i18n::tr("Device name").into());
            g.set_name_text(device_name(&s).into());
            g.set_name_open(true);
        } else if key == "act:build" {
            let n = BUILD_TAPS.with(|b| {
                b.set(b.get() + 1);
                b.get()
            });
            if pb(&s, "dev", false) {
                push_page(&ui, &s, "developer");
            } else if n >= 7 {
                s.store.data.prefs.insert("dev".into(), "1".into());
                s.store.save();
                toast(&ui, "Developer options enabled");
                push_page(&ui, &s, "developer");
            } else if n >= 3 {
                toast(&ui, &format!("{} more taps to open developer options", 7 - n));
            }
        } else if key == "act:clear_ram" {
            drop(s);
            ui.global::<Sys>().invoke_clean_ram();
        } else if key == "act:refresh_procs" {
            load_procs(&ui, &s);
        } else if let Some(pid) = key.strip_prefix("kill:") {
            let pid: i32 = pid.parse().unwrap_or(0);
            if s.live && pid > 1 && pid != std::process::id() as i32 {
                let p = pid.to_string();
                busy_then("act:refresh_procs", move || {
                    let out = std::process::Command::new("kill").args(["-TERM", &p]).output();
                    Some(match out {
                        Ok(o) if o.status.success() => format!("Stopped process {p}"),
                        _ => format!("Could not stop process {p}"),
                    })
                });
            }
        } else if key == "act:clear_caches" {
            if s.live {
                busy_then("act:clear_caches", || match sys::helper_out(&["cache-clear"]) {
                    Some(o) if !o.trim().is_empty() => Some(format!("Cleared caches: {} freed", o.trim())),
                    _ => Some("Cache clean finished".into()),
                });
            } else {
                toast(&ui, "Caches cleared (demo)");
            }
        } else if key == "act:cups_scan" {
            if s.live && !PRINT_BUSY.with(|b| b.replace(true)) {
                show(&ui, &s);
                busy_then("act:cups_scan", || {
                    let mut found: Vec<String> = Vec::new();
                    if let Some(o) = sys::helper_out(&["cups", "discover"]) {
                        for l in o.lines() {
                            let u = l.trim();
                            if (u.starts_with("ipp://") || u.starts_with("ipps://") || u.starts_with("dnssd://") || u.starts_with("http://") || u.starts_with("https://")) && !found.iter().any(|x| x == u) {
                                found.push(u.to_string());
                            }
                        }
                    }
                    found.truncate(12);
                    let n = found.len();
                    DISCOVERED.with(|d| *d.borrow_mut() = found);
                    PRINT_BUSY.with(|b| b.set(false));
                    Some(if n == 0 { "No network printers found. Make sure the printer is on the same Wi-Fi/LAN".into() } else { format!("Found {n} printer(s)") })
                });
            } else if !s.live {
                toast(&ui, "Printer search needs a real network (demo)");
            }
        } else if key == "act:cups_add" {
            open_prompt(&ui, "cups:add", "Add printer", "", "IP address or ipp:// URL", false);
        } else if let Some(uri) = key.strip_prefix("cupsadd:") {
            if s.live && !PRINT_BUSY.with(|b| b.replace(true)) {
                let u2 = uri.to_string();
                let base: String = uri.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
                let name: String = format!("cheip_{}", base.trim_matches('_')).chars().take(24).collect();
                busy_then("act:cups_add", move || {
                    PRINT_BUSY.with(|b| b.set(false));
                    match sys::helper_out(&["cups", "add", &name, &u2]) {
                        Some(o) if o.trim().starts_with("ok|") => Some(format!("Added printer {name}")),
                        Some(o) => Some(format!("Could not add printer: {}", first_line(&o))),
                        None => Some("Could not add printer".into()),
                    }
                });
            }
        } else if key == "act:print_test" {
            let p = PRINTERS.with(|p| p.borrow().first().map(|x| x.0.clone()));
            if let Some(p) = p {
                if s.live {
                    busy_then("act:print_test", move || match sys::helper_out(&["cups", "test", &p]) {
                        Some(o) if o.trim().starts_with("ok") => Some(format!("Test page sent to {p}")),
                        Some(o) => Some(format!("Print failed: {}", first_line(&o))),
                        None => Some("Print failed".into()),
                    });
                } else {
                    toast(&ui, "Test page sent (demo)");
                }
            }
        } else if let Some(id) = key.strip_prefix("cupscancel:") {
            let id = id.to_string();
            if s.live {
                busy_then("act:cups_jobs", move || {
                    let ok = sys::helper_out(&["cups", "cancel", &id]).is_some();
                    Some(if ok { format!("Cancelled print job {id}") } else { format!("Could not cancel job {id}") })
                });
            }
        } else if key == "act:scan" {
            if s.live && !MOBILE_BUSY.with(|b| b.replace(true)) {
                show(&ui, &s);
                busy_then("act:scan", || {
                    let res = crate::modem::scan_networks();
                    MOBILE_BUSY.with(|b| b.set(false));
                    match res {
                        Ok(nets) => {
                            let n = nets.len();
                            MOBILE_NETS.with(|m| *m.borrow_mut() = nets);
                            Some(format!("Found {n} carrier(s)"))
                        }
                        Err(e) => Some(format!("Carrier scan failed: {}", first_line(&e))),
                    }
                });
            } else if !s.live {
                toast(&ui, "Carrier scan needs the modem (demo)");
            }
        } else if let Some(code) = key.strip_prefix("reg:") {
            let code = if code == "auto" { String::new() } else { code.to_string() };
            register_carrier(&ui, &mut s, &code);
        } else if key == "act:apn_edit" {
            let cur = MOBILE.with(|m| m.borrow().as_ref().map(|i| i.apn.apn.clone())).unwrap_or_default();
            open_prompt(&ui, "apn:name", "APN name", &cur, "e.g. m3-world", false);
        } else if key == "act:apn_user" {
            let cur = MOBILE.with(|m| m.borrow().as_ref().map(|i| i.apn.username.clone())).unwrap_or_default();
            open_prompt(&ui, "apn:user", "APN username", &cur, "Leave empty if not needed", false);
        } else if key == "act:apn_pass" {
            open_prompt(&ui, "apn:pass", "APN password", "", "Leave empty if not needed", true);
        } else if key == "act:apn_reset" {
            if s.live {
                busy_then("act:apn", || match crate::radios::reset_apn() {
                    Ok(()) => Some("APN reset to carrier default".into()),
                    Err(e) => Some(format!("APN not reset: {}", first_line(&e))),
                });
            } else {
                toast(&ui, "APN reset to carrier default (demo)");
            }
        } else if key == "act:pin_enable" {
            open_prompt(&ui, "pin:enable", "Enable SIM PIN", "", "Current SIM PIN", true);
        } else if key == "act:pin_disable" {
            open_prompt(&ui, "pin:disable", "Disable SIM PIN", "", "Current SIM PIN", true);
        } else if key == "act:pin_change" {
            open_prompt(&ui, "pin:change_old", "Change SIM PIN", "", "Current SIM PIN", true);
        } else if key == "act:usage_reset" {
            let (rx, tx) = crate::radios::data_counters();
            s.store.data.prefs.insert("data_rx_base".into(), rx.to_string());
            s.store.data.prefs.insert("data_tx_base".into(), tx.to_string());
            s.store.save();
            toast(&ui, "Mobile data usage counter reset");
            show(&ui, &s);
        } else if key == "act:ussd" {
            drop(s);
            ui.global::<Shell>().invoke_open_app("phone".into(), 180.0, 260.0, 56.0);
            toast(&ui, "Dial a USSD code such as *100# in Phone");
        } else if let Some(i) = key.strip_prefix("ringtone:") {
            let i: i32 = i.parse().unwrap_or(0);
            let sysg = ui.global::<Sys>();
            sysg.set_ringtone(i);
            s.store.data.prefs.insert("ringtone".into(), i.to_string());
            s.store.data.prefs.remove("ringtone_custom");
            s.store.save();
            crate::feedback::stop_custom();
            crate::controller::play_system(crate::feedback::Sound::Ring(i), sysg.get_volume().max(0.3));
            show(&ui, &s);
        } else if let Some(i) = key.strip_prefix("notifsound:") {
            let i: i32 = i.parse().unwrap_or(0);
            ui.global::<Sys>().set_notif_tone(i);
            s.store.data.prefs.insert("notif_tone".into(), i.to_string());
            s.store.data.prefs.insert("p_notif_tone".into(), i.to_string());
            s.store.data.prefs.remove("notif_custom");
            s.store.save();
            crate::feedback::stop_custom();
            crate::controller::play_system(crate::feedback::Sound::Tone(i), 0.7);
            show(&ui, &s);
        } else if let Some(rest) = key.strip_prefix("snd:") {
            let (kind, idx) = rest.split_once(':').unwrap_or(("ring", "0"));
            let idx: usize = idx.parse().unwrap_or(0);
            let path = SOUND_FILES.with(|f| f.borrow().get(idx).cloned()).unwrap_or_default();
            if !path.is_empty() {
                let sysg = ui.global::<Sys>();
                let vol = sysg.get_volume().max(0.3);
                let (pref, builtin, is_ring) = if kind == "notif" {
                    ("notif_custom", crate::feedback::Sound::Tone(sysg.get_notif_tone()), false)
                } else {
                    ("ringtone_custom", crate::feedback::Sound::Ring(sysg.get_ringtone()), true)
                };
                s.store.data.prefs.insert(pref.into(), path.clone());
                s.store.save();
                if crate::feedback::custom_play(&path, vol, false, builtin) {
                    toast(&ui, if is_ring { "Ringtone set: previewing once (it loops on calls)" } else { "Notification sound set: previewing" });
                } else {
                    crate::controller::play_system(builtin, vol);
                    toast(&ui, "That file cannot be played: using the built-in sound");
                }
                show(&ui, &s);
            }
        } else if key == "act:ring_reset" {
            s.store.data.prefs.remove("ringtone_custom");
            s.store.save();
            crate::feedback::stop_custom();
            toast(&ui, "Ringtone reset to built-in");
            show(&ui, &s);
        } else if key == "act:notif_reset" {
            s.store.data.prefs.remove("notif_custom");
            s.store.save();
            crate::feedback::stop_custom();
            toast(&ui, "Notification sound reset to built-in");
            show(&ui, &s);
        } else if key == "act:dev_off" {
            s.store.data.prefs.insert("dev".into(), "0".into());
            s.store.save();
            STACK.with(|k| { k.borrow_mut().pop(); });
            show(&ui, &s);
            toast(&ui, "Developer options disabled");
        } else if key == "act:open_gadgets" {
            drop(s);
            ui.global::<Shell>().invoke_open_app("gadgets".into(), 180.0, 260.0, 56.0);
        } else if key == "act:open_terminal" {
            drop(s);
            ui.global::<crate::GadgetsG>().invoke_open_terminal();
        } else if key == "act:bugreport" {
            if s.live {
                toast(&ui, "Capturing bug report to ~/Downloads…");
                busy_then("act:bugreport", || {
                    match sys::helper_out(&["bugreport"]) {
                        Some(p) if !p.trim().is_empty() => Some(format!("Saved bug report: {}", std::path::Path::new(p.trim()).file_name().and_then(|n| n.to_str()).unwrap_or("Downloads"))),
                        _ => Some("Bug report capture failed".into()),
                    }
                });
            } else {
                toast(&ui, "Bug report saved to ~/Downloads (demo)");
            }
        } else if key == "act:open_log" {
            drop(s);
            ui.global::<Shell>().invoke_open_app("log".into(), 180.0, 260.0, 56.0);
        } else if key == "act:reboot_bl" {
            if s.live {
                toast(&ui, "Rebooting to Fastboot (lk2nd)…");
                std::thread::spawn(|| {
                    crate::system::helper(&["power", "bootloader"]);
                });
            } else {
                toast(&ui, "Reboot to Fastboot (demo)");
            }
        } else if key == "act:reboot_rec" {
            if s.live {
                toast(&ui, "Rebooting to Recovery…");
                std::thread::spawn(|| {
                    crate::system::helper(&["power", "recovery"]);
                });
            } else {
                toast(&ui, "Reboot to Recovery (demo)");
            }
        } else if key == "act:wifirestart" {
            if s.live && !busy_now() {
                // Restarting the chip must not switch Wi-Fi back on when the
                // user has it off (or airplane mode is on).
                let on = s.toggle_on("wifi");
                busy_then("act:wifirestart", move || {
                    Some(if sys::helper(&["wifi-restart", if on { "on" } else { "off" }]) { "Wi-Fi restarted" } else { crate::system::dev_str("Wi-Fi did not come back: restart the phone") }.to_string())
                });
            }
        } else if let Some(v) = key.strip_prefix("navbtn:") {
            // the pref callback borrows the state: after this handler is done
            let v: i32 = v.parse().unwrap_or(0);
            let w = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
                if let Some(ui) = w.upgrade() {
                    ui.global::<Sys>().invoke_pref("nav_buttons".into(), v);
                    refresh(&ui);
                }
            });
        } else if key == "act:windows" {
            if WIN_ARMED.with(|e| e.replace(true)) {
                WIN_ARMED.with(|e| e.set(false));
                if s.live && !busy_now() {
                    busy_then("act:windows", || {
                        Some(if sys::helper(&["windows"]) { "Restarting into Windows Phone" } else { "Boot menu not found: set it up again from the installer page" }.to_string())
                    });
                }
            }
            show(&ui, &s);
        } else if let Some(k) = key.strip_prefix("lock:") {
            let kind: i32 = k.parse().unwrap_or(0);
            if kind != lock_type(&s) {
                if lock_type(&s) != 0 {
                    // changing it asks for the current PIN or pattern first
                    LOCK_NEXT.with(|n| n.set(kind));
                    ui.global::<Settings>().set_lock_verify(true);
                } else {
                    lock_choose(&ui, &mut s, kind);
                }
            }
            show(&ui, &s);
        } else if let Some(mac) = key.strip_prefix("bt:") {
            if s.live {
                drop(s);
                bt_tap(&ui, mac);
            }
        } else if key == "act:btforget" {
            BT_FORGET.with(|f| f.set(!f.get()));
            show(&ui, &s);
        } else if key == "act:tz" {
            // the time zone picker over everything (Clock's city list, all zones)
            drop(s);
            crate::ctl_clock::open_zone_picker(&ui);
        } else if key == "act:setdt" {
            // the first-start date and time pickers, Done applies
            let now = chrono::Local::now();
            let g = ui.global::<crate::Setup>();
            use chrono::{Datelike, Timelike};
            g.set_year(now.year());
            g.set_month(now.month() as i32);
            g.set_day(now.day() as i32);
            g.set_hour(now.hour() as i32);
            g.set_minute(now.minute() as i32);
            g.invoke_month_changed(now.year(), now.month() as i32);
            g.set_editing(true);
            g.set_step(1);
            g.set_show(true);
        } else if key == "act:btscan" {
            if s.live && !BT_SCANNING.with(|b| b.replace(true)) {
                show(&ui, &s);
                drop(s);
                bt_scan(&ui);
            }
        } else if key == "act:resetnet" {
            BT.with(|b| b.borrow_mut().clear());
            if s.live {
                if !busy_now() {
                    busy_then("act:resetnet", || {
                        sys::helper(&["netreset"]);
                        for d in sys::bt_devices().into_iter().filter(|d| d.paired) {
                            sys::bt_forget(&d.mac);
                        }
                        Some("Saved Wi-Fi networks and paired devices forgotten".into())
                    });
                }
            } else {
                toast(&ui, "Saved Wi-Fi networks and paired devices forgotten");
            }
        } else if key == "act:resetprefs" {
            // the screen lock and developer options are not preferences:
            // clearing them would drop the PIN without asking for it
            let keep: Vec<(String, String)> = ["dev", "lock_type", "lock_hash"]
                .iter()
                .filter_map(|k| s.store.data.prefs.get(*k).map(|v| (k.to_string(), v.clone())))
                .collect();
            s.store.data.prefs.clear();
            s.store.data.prefs.extend(keep);
            s.store.save();
            apply_lock(&ui, &s);
            apply_grid(&ui, &s);
            toast(&ui, "App preferences reset, some apply after a restart");
            show(&ui, &s);
        } else if key == "act:clear_nothist" {
            s.hist.clear();
            toast(&ui, "Notification history cleared");
            show(&ui, &s);
        } else if key == "act:bl_add" {
            open_prompt(&ui, "bl:num", "Block a number", "", "Phone number, e.g. +84 912 345 678", false);
        } else if let Some(num) = key.strip_prefix("bl:") {
            let cur = s.store.data.prefs.get("blocklist").cloned().unwrap_or_default();
            let next: Vec<&str> = cur.split(',').filter(|x| !x.is_empty() && *x != num).collect();
            s.store.data.prefs.insert("blocklist".into(), next.join(","));
            s.store.save();
            toast(&ui, &format!("Unblocked: {num}"));
            show(&ui, &s);
        } else if key == "act:sched_time" {
            let cur = sched_time(&s);
            open_prompt(&ui, "sched:time", "Scheduled time", &cur, "24-hour HH:MM, e.g. 03:00", false);
        } else if key == "act:backup_export" {
            let excluded = |k: &str| {
                let kl = k.to_ascii_lowercase();
                ["hash", "pass", "pin", "secret", "token", "vault", "clip", "key"].iter().any(|w| kl.contains(w))
            };
            let mut map = serde_json::Map::new();
            for (k, v) in s.store.data.prefs.iter() {
                if !excluded(k) {
                    map.insert(k.clone(), serde_json::Value::String(v.clone()));
                }
            }
            let body = serde_json::json!({ "format": "cheip-backup", "version": 1, "created": chrono::Local::now().to_rfc3339(), "prefs": map }).to_string();
            let dir = crate::files::downloads();
            let name = format!("cheip-backup-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S"));
            let path = dir.join(&name);
            match std::fs::write(&path, body) {
                Ok(_) => toast(&ui, &format!("Backup saved: ~/Downloads/{name}")),
                Err(e) => toast(&ui, &format!("Backup failed: {e}")),
            }
        } else if key == "act:backup_import" {
            let excluded = |k: &str| {
                let kl = k.to_ascii_lowercase();
                ["hash", "pass", "pin", "secret", "token", "vault", "clip", "key"].iter().any(|w| kl.contains(w))
            };
            let dir = crate::files::downloads();
            let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    let n = e.file_name().to_string_lossy().to_string();
                    if n.starts_with("cheip-backup-") && n.ends_with(".json") {
                        if let Ok(mt) = e.metadata().and_then(|m| m.modified()) {
                            if best.as_ref().map(|(t, _)| mt > *t).unwrap_or(true) {
                                best = Some((mt, p));
                            }
                        }
                    }
                }
            }
            let Some((_, path)) = best else {
                toast(&ui, "No backup found in ~/Downloads (cheip-backup-*.json)");
                return;
            };
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("backup").to_string();
            match std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
                Some(v) => {
                    let prefs = v.get("prefs").and_then(|p| p.as_object()).cloned().unwrap_or_default();
                    let mut n = 0usize;
                    for (k, val) in prefs.iter() {
                        if excluded(k) {
                            continue;
                        }
                        if let Some(sv) = val.as_str() {
                            s.store.data.prefs.insert(k.clone(), sv.to_string());
                            n += 1;
                        }
                    }
                    s.store.save();
                    // push the restored settings to the running system
                    crate::controller::push_all(&ui, &s);
                    apply_lock(&ui, &s);
                    apply_grid(&ui, &s);
                    let fsc: f32 = s.store.data.prefs.get("font_scale").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0).clamp(0.85, 1.30);
                    ui.global::<Style>().set_font_scale(fsc);
                    ui.global::<Theme>().set_font_scale(fsc);
                    ui.global::<Sys>().set_charge_alert(pb(&s, "charge_alert", true));
                    ui.global::<Sys>().set_guest_on(pb(&s, "guest_on", false));
                    ui.global::<Sys>().set_nav_swap(pb(&s, "nav_swap", false));
                    let sd_m = if pb(&s, "sd_default", false) { sys::sd_mount() } else { None };
                    crate::camera::set_sd_dir(sd_m.clone());
                    crate::files::set_downloads_base(sd_m.map(|m| m.join("Cheip")));
                    let w = ui.as_weak();
                    slint::Timer::single_shot(std::time::Duration::from_millis(0), move || {
                        if let Some(ui) = w.upgrade() {
                            crate::controller::update_night(&ui);
                        }
                    });
                    show(&ui, &s);
                    toast(&ui, &format!("Restored {n} settings from {name}"));
                }
                None => toast(&ui, &format!("Could not read {name}: not a valid backup file")),
            }
        } else if key == "act:old_clean" {
            if s.live {
                busy_then("act:old_clean", || match sys::helper_out(&["old-clean", "30"]) {
                    Some(o) => {
                        let mut cnt = 0u64;
                        let mut bytes = 0u64;
                        for l in o.lines() {
                            if let Some((c, b)) = l.trim().split_once('|') {
                                cnt = c.trim().parse().unwrap_or(0);
                                bytes = b.trim().parse().unwrap_or(0);
                            }
                        }
                        Some(format!("Removed {cnt} old file(s), freed {}", crate::files::human_size(bytes)))
                    }
                    None => Some("Could not clean Downloads".into()),
                });
            } else {
                toast(&ui, "Old Downloads cleaned (demo)");
            }
        } else if key == "act:sd_speed" {
            if let Some(m) = sys::sd_mount() {
                if s.live {
                    busy_then("act:sd_speed", move || {
                        let dir = m.join("Cheip");
                        let _ = std::fs::create_dir_all(&dir);
                        let path = dir.join(".cheip-speed-test");
                        let chunk = vec![0x5Au8; 1024 * 1024];
                        let mut write_ok = false;
                        let t0 = std::time::Instant::now();
                        if let Ok(mut f) = std::fs::File::create(&path) {
                            use std::io::Write;
                            let mut ok = true;
                            for _ in 0..16 {
                                if f.write_all(&chunk).is_err() {
                                    ok = false;
                                    break;
                                }
                            }
                            let _ = f.sync_all();
                            write_ok = ok;
                        }
                        let wsecs = t0.elapsed().as_secs_f64().max(0.001);
                        let t1 = std::time::Instant::now();
                        let mut read_bytes = 0usize;
                        if write_ok {
                            use std::io::Read;
                            if let Ok(mut f) = std::fs::File::open(&path) {
                                let mut buf = vec![0u8; 1024 * 1024];
                                loop {
                                    match f.read(&mut buf) {
                                        Ok(0) => break,
                                        Ok(n) => read_bytes += n,
                                        Err(_) => break,
                                    }
                                }
                            }
                        }
                        let rsecs = t1.elapsed().as_secs_f64().max(0.001);
                        let _ = std::fs::remove_file(&path);
                        if !write_ok || read_bytes == 0 {
                            return Some("microSD speed check failed: the card did not accept the test file".into());
                        }
                        let wmb = 16.0 / wsecs;
                        let rmb = (read_bytes as f64 / 1048576.0) / rsecs;
                        Some(format!("microSD speed: write {wmb:.1} MB/s · read {rmb:.1} MB/s (16 MB test file)"))
                    });
                } else {
                    toast(&ui, "microSD speed check needs the real card (demo)");
                }
            }
        } else if key == "act:erase" {
            if ERASE_ARMED.with(|e| e.replace(true)) {
                ERASE_ARMED.with(|e| e.set(false));
                let d = &mut s.store.data;
                d.notes.clear();
                d.messages.clear();
                d.calls.clear();
                d.contacts.clear();
                d.events.clear();
                d.alarms.clear();
                s.store.save();
                crate::ctl_clock::push_alarms(&ui, &[]);
                toast(&ui, "All data erased");
            }
            show(&ui, &s);
        }
    }));
    s.on_row_toggled(|key, on| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let key = key.to_string();
        if let Some(id) = key.strip_prefix("ploc:") {
            // Settings > Location: per-app location switch, same as App info
            crate::perms::set(id, "loc", on);
            refresh(&ui);
            return;
        }
        if let Some(rest) = key.strip_prefix("pm:") {
            // Privacy & app permissions: "pm:<permission>:<app>"
            if let Some((perm, id)) = rest.split_once(':') {
                if let Some(st) = shared() {
                    let mut s = st.borrow_mut();
                    if perm == "notif" {
                        let mut l: Vec<String> = s.store.data.prefs.get("notif_off").cloned().unwrap_or_default().split(',').filter(|x| !x.is_empty() && *x != id).map(String::from).collect();
                        if !on {
                            l.push(id.to_string());
                        }
                        s.store.data.prefs.insert("notif_off".into(), l.join(","));
                        s.store.save();
                    } else {
                        crate::perms::set(id, perm, on);
                    }
                    show(&ui, &s);
                }
            }
            return;
        }
        if let Some(id) = key.strip_prefix("al:") {
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                let mut l: Vec<String> = s.store.data.prefs.get("applock").cloned().unwrap_or_default().split(',').filter(|x| !x.is_empty() && *x != id).map(String::from).collect();
                if on {
                    l.push(id.to_string());
                }
                s.store.data.prefs.insert("applock".into(), l.join(","));
                s.store.save();
                show(&ui, &s);
            }
            return;
        }
        if let Some(id) = key.strip_prefix("gh:") {
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                let mut l: Vec<String> = s.store.data.prefs.get("guest_hide").cloned().unwrap_or_default().split(',').filter(|x| !x.is_empty() && *x != id).map(String::from).collect();
                if on {
                    l.push(id.to_string());
                }
                s.store.data.prefs.insert("guest_hide".into(), l.join(","));
                s.store.save();
                if s.store.data.prefs.get("guest_on").map(|v| v == "1").unwrap_or(false) {
                    crate::controller::push_apps(&ui, &s);
                }
                show(&ui, &s);
            }
            return;
        }
        if let Some(id) = key.strip_prefix("t:") {
            ui.global::<Sys>().invoke_toggle(id.into());
            // When Bluetooth is switched on inside Settings > Connected devices,
            // wait briefly for rfkill unblock + adapter power-on, then auto-scan.
            if id == "bt" && on && ui.global::<Sys>().get_bt_on() {
                let live = shared().map(|st| st.borrow().live).unwrap_or(false);
                if live {
                    let weak = ui.as_weak();
                    slint::Timer::single_shot(std::time::Duration::from_millis(1400), move || {
                        let Some(ui) = weak.upgrade() else { return };
                        if !BT_SCANNING.with(|b| b.replace(true)) {
                            refresh(&ui);
                            bt_scan(&ui);
                        }
                    });
                }
            } else if id == "bt" && !on {
                BT.with(|b| b.borrow_mut().clear());
            }
        } else if let Some(id) = key.strip_prefix("n:") {
            // notifications of one app: the same list the app's own options use
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                let mut l: Vec<String> = s.store.data.prefs.get("notif_off").cloned().unwrap_or_default().split(',').filter(|x| !x.is_empty() && *x != id).map(String::from).collect();
                if !on {
                    l.push(id.to_string());
                }
                s.store.data.prefs.insert("notif_off".into(), l.join(","));
                s.store.save();
                show(&ui, &s);
            }
        } else if key == "ch:test" {
            // the update channel lives in the system (helper): apk repository and manifest
            let live = shared().map(|st| st.borrow().live).unwrap_or(false);
            if !live {
                if let Some(st) = shared() {
                    let mut s = st.borrow_mut();
                    s.store.data.prefs.insert("ch_test".into(), if on { "1" } else { "0" }.into());
                    s.store.save();
                }
            } else if !busy_now() {
                busy_then("ch:test", move || {
                    let ch = if on { "test" } else { "stable" };
                    Some(if !sys::helper(&["channel", ch]) {
                        "Could not change the update channel".to_string()
                    } else if on {
                        "Test updates on: check for updates".to_string()
                    } else {
                        "Back to stable updates".to_string()
                    })
                });
            }
        } else if key == "x:autotime" {
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert("autotime".into(), if on { "1" } else { "0" }.into());
                s.store.save();
                let live = s.live;
                show(&ui, &s);
                drop(s);
                if live {
                    busy_while("x:autotime", move || { crate::system::helper(&["autotime", if on { "on" } else { "off" }]); });
                }
            }
        } else if key == "x:deepsleep" {
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert("deepsleep".into(), if on { "1" } else { "0" }.into());
                s.store.save();
                let live = s.live;
                drop(s);
                if live {
                    busy_while("x:deepsleep", move || { crate::system::helper(&["deepsleep", if on { "on" } else { "off" }]); });
                }
                toast(&ui, if on { "Deep sleep on from the next restart" } else { "Deep sleep off from the next restart" });
            }
        } else if key == "x:autosleep" {
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert("autosleep".into(), if on { "1" } else { "0" }.into());
                s.store.save();
            }
        } else if key == "x:gpuoc" {
            // Graphics overclock: in the device tree, used from the next
            // start, with the same crash guard as before (oc-gpu-testing)
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert("gpu_oc".into(), if on { "1" } else { "0" }.into());
                s.store.save();
                let live = s.live;
                drop(s);
                if live {
                    crate::system::flag("oc-gpu-crashed", false);
                    busy_while("x:gpuoc", move || { crate::system::helper(&["gpu-overclock", if on { "on" } else { "off" }]); });
                }
                toast(&ui, if on { "Graphics overclock on from the next restart" } else { "Graphics overclock off from the next restart" });
            }
        } else if key == "x:gpu_ui_off" {
            let live = shared().map(|st| st.borrow().live).unwrap_or(false);
            if live {
                busy_then("x:gpu_ui_off", move || {
                    let ok = sys::helper(&["gpu-ui", if on { "off" } else { "on" }]);
                    Some(if !ok {
                        "Could not change the interface renderer".to_string()
                    } else if on {
                        "Software renderer selected: restart to apply".to_string()
                    } else {
                        "Skia OpenGL renderer selected: restart to apply".to_string()
                    })
                });
            } else {
                toast(&ui, if on { "Software renderer selected (demo)" } else { "Skia OpenGL renderer selected (demo)" });
            }
        } else if key == "x:remote" {
            crate::system::flag("remote-on", on);
        } else if key == "x:overclock" {
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert("overclock".into(), if on { "1" } else { "0" }.into());
                s.store.save();
                // the speed picked on the slider (it may be a turbo step)
                let khz = s.store.data.prefs.get("cpu_khz").and_then(|v| v.parse::<u32>().ok());
                let live = s.live;
                drop(s);
                if live {
                    crate::system::flag("oc-crashed", false);
                    busy_while("x:overclock", move || {
                        crate::system::helper(&["overclock", if on { "on" } else { "off" }]);
                        if on {
                            // boost on and the chosen top speed applied now
                            match khz {
                                Some(k) => { crate::system::helper(&["perf", &k.to_string()]); }
                                None => { crate::system::helper(&["cpu-apply"]); }
                            }
                            // ten stable minutes: the overclock is kept across restarts
                            std::thread::spawn(|| {
                                std::thread::sleep(std::time::Duration::from_secs(600));
                                crate::system::helper(&["overclock", "ok"]);
                            });
                        }
                    });
                }
                toast(&ui, if on { "Overclock on: the faster steps are on the CPU slider" } else { "Overclock off" });
            }
        } else if key == "x:autobright" {
            crate::ctl_bright::set(&ui, on);
        } else if key == "x:autorotate" {
            crate::ctl_rotate::set(&ui, on);
        } else if key == "usb:files" {
            crate::controller::set_usb_files(&ui, on);
        } else if key == "usb:hid" {
            ui.global::<crate::GadgetsG>().invoke_toggle_hid(on);
        } else if key == "usb:tether" {
            ui.global::<crate::GadgetsG>().invoke_toggle_tether(on);
        } else if key == "x:webdrop" {
            ui.global::<crate::GadgetsG>().invoke_toggle_webdrop(on);
        } else if key == "x:mirror" {
            ui.global::<crate::GadgetsG>().invoke_toggle_mirror(on);
        } else if key == "style:dark" {
            ui.global::<Style>().invoke_set_theme(if on { 0 } else { 1 });
        } else if key == "style:amoled" {
            ui.global::<Style>().invoke_set_palette(0);
            ui.global::<Style>().invoke_set_scheme(if on { 5 } else { 0 });
        } else if let Some(k) = key.strip_prefix("p:") {
            let mut aod_off = false;
            if let Some(st) = shared() {
                let mut s = st.borrow_mut();
                s.store.data.prefs.insert(k.to_string(), if on { "1" } else { "0" }.into());
                s.store.save();
                if k == "h24" {
                    crate::controller::set_h24(on);
                }
                if k == "noanim" {
                    // keep the animation scale preference in sync with the switch
                    let cur = s.store.data.prefs.get("anim_scale").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
                    if on && cur > 0.01 {
                        s.store.data.prefs.insert("anim_scale_saved".into(), format!("{cur:.1}"));
                        s.store.data.prefs.insert("anim_scale".into(), "0.0".into());
                        ui.global::<Theme>().set_anim_scale(0.0);
                    } else if !on && cur <= 0.01 {
                        let prev = s.store.data.prefs.get("anim_scale_saved").and_then(|v| v.parse::<f32>().ok()).filter(|v| *v > 0.01).unwrap_or(1.0);
                        s.store.data.prefs.insert("anim_scale".into(), format!("{prev:.1}"));
                        ui.global::<Theme>().set_anim_scale(prev);
                    }
                    s.store.save();
                    crate::controller::set_no_anim_pref(&ui, on);
                    toast(&ui, if on { "Animations removed (0 ms)" } else { "Animations restored" });
                }
                if k == "flat" {
                    ui.global::<Theme>().set_flat(on);
                    toast(&ui, if on { "Blur shadows disabled (faster GPU)" } else { "Blur shadows enabled" });
                }
                if k == "standby_clean" {
                    ui.global::<Sys>().set_standby_clean(on);
                }
                if k == "smart_aod" {
                    ui.global::<Sys>().set_smart_aod(on);
                    if !on {
                        aod_off = true;
                    }
                    toast(&ui, if on { "Smart AOD ON" } else { "Smart AOD OFF" });
                }
                if k == "fps" {
                    ui.global::<Sys>().set_show_fps(on);
                }
                if k == "show_taps" {
                    ui.global::<Sys>().set_show_taps(on);
                    crate::controller::SHOW_TAPS_ON.store(on, std::sync::atomic::Ordering::Relaxed);
                    if !on {
                        ui.global::<Sys>().set_tap_on(false);
                    }
                }
                if k == "net_speed" {
                    ui.global::<Sys>().set_net_speed_on(on);
                    if !on {
                        ui.global::<Sys>().set_net_speed_text("".into());
                    }
                }
                if k == "edge_light" {
                    ui.global::<Sys>().set_edge_light_on(on);
                    if on && !ui.global::<Theme>().get_lite() && !ui.global::<Theme>().get_no_anim() {
                        let n = ui.global::<Sys>().get_edge_pulse();
                        ui.global::<Sys>().set_edge_pulse(n + 1);
                    }
                }
                if k == "cups" {
                    CUPS_ON.with(|c| c.set(on));
                    let live = s.live;
                    if live {
                        busy_then("p:cups", move || {
                            let ok = sys::helper(&["cups", if on { "on" } else { "off" }]);
                            Some(if ok {
                                if on { "Print service on".to_string() } else { "Print service off".to_string() }
                            } else {
                                "Could not change the print service".to_string()
                            })
                        });
                    }
                }
                if k == "roaming" {
                    MOBILE.with(|m| {
                        if let Some(i) = m.borrow_mut().as_mut() {
                            i.roaming = on;
                        }
                    });
                    let live = s.live;
                    if live {
                        busy_then("p:roaming", move || match crate::radios::set_roaming_allow(on) {
                            Ok(()) => Some(if on { "Data roaming allowed".to_string() } else { "Data roaming blocked".to_string() }),
                            Err(e) => Some(format!("Roaming not changed: {}", first_line(&e))),
                        });
                    }
                }
                if k == "aod_media" {
                    ui.global::<Sys>().set_aod_media(on);
                }
                if k == "aod_weather" {
                    ui.global::<Sys>().set_aod_weather(on);
                }
                if k == "aod_notifs" {
                    ui.global::<Sys>().set_aod_notifs(on);
                }
                if k == "edge_panel" {
                    ui.global::<Sys>().set_edge_panel(on);
                    if !on {
                        ui.global::<Shell>().set_edge_open(false);
                    }
                }
                if k == "perf_hud" {
                    ui.global::<Sys>().set_perf_hud(on);
                }
                if k == "bold_text" {
                    ui.global::<Style>().set_bold_text(on);
                }
                if k == "extra_dim" {
                    ui.global::<Sys>().set_extra_dim(on);
                }
                if k == "layout_bounds" {
                    ui.global::<Sys>().set_layout_bounds(on);
                }
                if k == "nav_buttons" {
                    ui.global::<Sys>().set_nav_buttons(on);
                    s.store.data.prefs.insert("p_nav_buttons".into(), if on { "1" } else { "0" }.into());
                    s.store.save();
                }
                if k == "touchvib" {
                    ui.global::<Sys>().set_touch_vib(on);
                    s.store.data.prefs.insert("p_touchvib".into(), if on { "1" } else { "0" }.into());
                    s.store.save();
                }
                if k == "kbd_vibrate" {
                    ui.global::<Sys>().set_kbd_vibrate(on);
                    s.store.data.prefs.insert("p_kbd_vibrate".into(), if on { "1" } else { "0" }.into());
                    s.store.save();
                }
                if k == "adblock" {
                    ui.global::<Sys>().set_adblock_on(on);
                    if s.live {
                        std::thread::spawn(move || { crate::system::helper(&["adblock", if on { "on" } else { "off" }]); });
                    }
                    toast(&ui, if on { "Private DNS AdBlocker ON" } else { "Private DNS AdBlocker OFF" });
                }
                if k == "labels" {
                    ui.global::<Style>().set_labels(on);
                }
                if k == "bat_pct" {
                    ui.global::<Sys>().set_show_battery_pct(on);
                }
                if k == "dt_sleep" {
                    ui.global::<Sys>().set_double_tap_sleep(on);
                }
                if k == "dt_wake" {
                    ui.global::<Sys>().set_double_tap_wake(on);
                }
                if k == "smart_rotate" {
                    ui.global::<Sys>().set_smart_rotate(on);
                    let ar = ui.global::<Sys>().get_auto_rotate();
                    drop(s);
                    crate::ctl_rotate::apply(&ui, ar);
                    refresh(&ui);
                    return;
                }
                if k == "pocket_mode" {
                    ui.global::<Sys>().set_pocket_mode(on);
                }
                if k == "vol_skip" {
                    ui.global::<Sys>().set_vol_skip(on);
                    crate::keys::VOL_SKIP_ON.store(on, std::sync::atomic::Ordering::Relaxed);
                }
                if k == "three_finger_shot" {
                    ui.global::<Sys>().set_three_finger_shot(on);
                    #[cfg(feature = "native")]
                    crate::ctl_wl::THREE_FINGER_SHOT_ON.store(on, std::sync::atomic::Ordering::Relaxed);
                }
                if k == "standby_desk" {
                    ui.global::<Sys>().set_standby_desk(on);
                }
                if k == "standby_photos" {
                    ui.global::<Sys>().set_standby_photos(on);
                }
                if k == "bedtime" {
                    ui.global::<Sys>().set_bedtime_on(on);
                    drop(s);
                    crate::controller::update_bedtime(&ui);
                    refresh(&ui);
                    return;
                }
                if k == "android_autohib" {
                    ui.global::<Sys>().set_android_autohib(on);
                    #[cfg(feature = "native")]
                    crate::ctl_wl::AUTO_HIBERNATE.store(on, std::sync::atomic::Ordering::Relaxed);
                }
                if k == "charge_alert" {
                    ui.global::<Sys>().set_charge_alert(on);
                    toast(&ui, if on { "Full-charge alert on" } else { "Full-charge alert off" });
                }
                if k == "night_reading" {
                    let was = ui.global::<Sys>().get_reading_mode();
                    let owned = s.store.data.prefs.remove("nr_gray").is_some();
                    if on && !was {
                        s.store.data.prefs.insert("nr_gray".into(), "1".into());
                    }
                    s.store.save();
                    drop(s);
                    if on && !was {
                        crate::controller::toggle_reading_mode(&ui);
                    } else if !on && owned && was {
                        crate::controller::toggle_reading_mode(&ui);
                    }
                    crate::controller::update_night(&ui);
                    refresh(&ui);
                    return;
                }
                if k == "sd_default" {
                    let m = if on { sys::sd_mount() } else { None };
                    crate::camera::set_sd_dir(m.clone());
                    crate::files::set_downloads_base(m.as_ref().map(|x| x.join("Cheip")));
                    if on && m.is_none() {
                        toast(&ui, "No microSD card mounted: keeping internal storage");
                    } else {
                        toast(&ui, if on { "Camera photos & Downloads saved to microSD (/Cheip)" } else { "Camera photos & Downloads saved to internal storage" });
                    }
                }
                if k == "guest_mode" {
                    ui.global::<Sys>().set_guest_on(on);
                    if on {
                        s.store.data.prefs.insert("guest_started".into(), chrono::Local::now().timestamp().to_string());
                        toast(&ui, "Guest / Kids profile on: hidden apps are not shown");
                    } else {
                        s.store.data.prefs.remove("guest_started");
                        toast(&ui, "Guest / Kids profile off");
                    }
                    s.store.save();
                    crate::controller::push_apps(&ui, &s);
                    drop(s);
                    refresh(&ui);
                    return;
                }
                if k == "nightlight" {
                    crate::controller::push_toggles(&ui, &s);
                    drop(s);
                    crate::controller::update_night(&ui);
                }
            }
            if aod_off {
                crate::controller::smart_aod_off(&ui);
            }
        }
        refresh(&ui);
    });
    s.on_row_slid(|key, v| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        if key.as_str() == "sl:cpu" {
            if let Some(st) = crate::controller::shared() {
                let mut st = st.borrow_mut();
                let steps = cpu_steps(&st);
                let i = ((v * (steps.len().max(2) - 1) as f32).round() as usize).min(steps.len().saturating_sub(1));
                let k = steps.get(i).copied().unwrap_or(1190400);
                if cpu_khz(&st, &steps) != k {
                    st.store.data.prefs.insert("cpu_khz".into(), k.to_string());
                    st.store.save();
                    if st.live {
                        // /var/lib/cheip belongs to root: the shell's own write
                        // failed in silence and cpu-apply never saw the new speed
                        // (overclock stuck at 1.19 GHz). The helper writes the
                        // file and applies it
                        busy_while("sl:cpu", move || { crate::system::helper(&["perf", &k.to_string()]); });
                    }
                    drop(st);
                    refresh(&ui);
                }
            }
            return;
        }
        if key.as_str() == "sl:zram" {
            let step = ((v * 4.0).round() as usize).min(4);
            if let Some(st) = crate::controller::shared() {
                let mut st = st.borrow_mut();
                if zram_step(&st) != step {
                    st.store.data.prefs.insert("zram".into(), mb_label(zram_steps()[step]));
                    st.store.save();
                    let live = st.live;
                    drop(st);
                    refresh(&ui);
                    // applied once the finger rests: resizing swap is slow
                    if live {
                        let g = ZRAM_GEN.with(|c| { c.set(c.get() + 1); c.get() });
                        slint::Timer::single_shot(std::time::Duration::from_millis(1500), move || {
                            if ZRAM_GEN.with(|c| c.get()) == g {
                                let mb = zram_steps()[step];
                                busy_while("sl:zram", move || {
                                    sys::helper(&["zram", &mb.to_string()]);
                                });
                            }
                        });
                    }
                }
            }
            return;
        }
        if key.as_str() == "sl:dispsize" {
            let step = ((v * 2.0).round() as i32).clamp(0, 2);
            if ui.global::<Sys>().get_display_size() != step {
                ui.global::<Sys>().invoke_set_display_size(step);
            }
            refresh(&ui);
            return;
        }
        if key.as_str() == "sl:nightlevel" {
            if let Some(st) = crate::controller::shared() {
                if let Ok(mut st) = st.try_borrow_mut() {
                    st.store.data.prefs.insert("nightlevel".into(), format!("{v:.2}"));
                    st.store.save();
                }
            }
            crate::controller::update_night(&ui);
            return;
        }
        if key.as_str() == "sl:brightness" {
            let sysg = ui.global::<Sys>();
            sysg.set_brightness(v);
            sysg.invoke_brightness_changed(v);
        }
    });
    s.on_wifi_scan(with!(ui, st, |ui, s| {
        // one search at a time: the wheel is already turning
        if s.live && !ui.global::<Settings>().get_wifi_busy() {
            scan(&ui, None);
        }
    }));
    s.on_wifi_connect(with!(ui, st, |ui, s, row, pass| {
        let g = ui.global::<Settings>();
        if !s.live || g.get_wifi_busy() || !s.toggle_on("wifi") { return; }
        let ssid = row.ssid.to_string();
        let id = row.uuid.to_string();
        let secure = row.secure;
        let pass = pass.to_string();
        hide_wifi_private(&ui);
        g.set_wifi_busy(true);
        g.set_wifi_msg(format!("Connecting to {ssid}…").into());
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            let res = crate::wifi::connect(&ssid, &id, &pass, secure);
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = weak.upgrade() else { return };
                let g = ui.global::<Settings>();
                g.set_wifi_busy(false);
                let msg = match res {
                    Ok(()) => format!("Connected to {ssid}"),
                    Err(e) => e.into(),
                };
                if g.get_page() == "wifi-profile" {
                    if res.is_ok() { g.invoke_back(); }
                    toast(&ui, &msg);
                } else if g.get_page() == "wifi" { scan(&ui, Some(msg)); }
            });
        });
    }));
    s.on_wifi_details(with!(ui, st, |ui, s, row| {
        let g = ui.global::<Settings>();
        if row.uuid.is_empty() || g.get_wifi_busy() { return; }
        g.set_wifi_address(row.address.clone());
        g.set_wifi_gateway(row.gateway.clone());
        g.set_wifi_dns(row.dns.clone());
        g.set_wifi_proxy(row.proxy.clone());
        g.set_wifi_edit(row);
        push_page(&ui, &s, "wifi-profile");
    }));
    s.on_wifi_action(with!(ui, st, |ui, s, action| {
        let g = ui.global::<Settings>();
        if !s.live || g.get_wifi_busy() || g.get_page() != "wifi-profile" { return; }
        hide_wifi_private(&ui);
        if action == "hide" { return; }
        let row = g.get_wifi_edit();
        let p = crate::wifi::Profile {
            id: row.uuid.to_string(), ssid: row.ssid.to_string(), auto: row.auto_join,
            manual: row.manual, address: g.get_wifi_address().to_string(), gateway: g.get_wifi_gateway().to_string(),
            dns: g.get_wifi_dns().to_string(), mac: row.mac.to_string(), band: row.band.to_string(),
            proxy: g.get_wifi_proxy().to_string(), ..Default::default()
        };
        let weak = ui.as_weak();
        g.set_wifi_busy(true);
        std::thread::spawn(move || {
            let qr = if action == "share" { crate::wifi::share(&p.id) } else { None };
            let result = match action.as_str() {
                "save" | "forget" => crate::wifi::change(&p, action == "forget"),
                _ => Err("QR sharing is unavailable for this connection"),
            };
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = weak.upgrade() else { return };
                let g = ui.global::<Settings>();
                g.set_wifi_busy(false);
                if !page_open("wifi-profile") || g.get_wifi_edit().uuid.as_str() != p.id || ui.global::<Shell>().get_screen_off() { return; }
                if let Some((rgb, n)) = qr {
                    let pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(&rgb, n, n);
                    g.set_wifi_qr(slint::Image::from_rgb8(pixels));
                    g.set_qr_visible(true);
                    slint::Timer::single_shot(std::time::Duration::from_secs(45), move || {
                        if let Some(ui) = crate::controller::ui_handle() {
                            let g = ui.global::<Settings>();
                            g.set_wifi_qr(Default::default());
                            g.set_qr_visible(false);
                        }
                    });
                } else {
                    if result.is_ok() { g.invoke_back(); }
                    toast(&ui, result.unwrap_or_else(|err| err));
                }
            });
        });
    }));
}

/// Fake Bluetooth devices for screenshots and tests (Bluetooth switched on)
pub fn demo_bt(ui: &AppWindow, devs: Vec<sys::BtDev>) {
    if let Some(st) = shared() {
        if let Some(t) = st.borrow_mut().toggles.iter_mut().find(|t| t.id == "bt") {
            t.on = true;
        }
    }
    BT.with(|b| *b.borrow_mut() = devs);
    refresh(ui);
}

/// The Settings page on screen now (for live readings)
pub fn page_open(page: &str) -> bool {
    crate::controller::ui_handle()
        .map(|ui| ui.global::<Shell>().get_app_open() && ui.global::<Shell>().get_app_id() == "settings" && ui.global::<crate::Settings>().get_page() == page)
        .unwrap_or(false)
}

/// Home grid columns and icon size from Settings
pub fn apply_grid(ui: &AppWindow, st: &State) {
    let style = ui.global::<crate::Style>();
    // "4 x 3": four columns, three rows; older values ("3 columns") have no
    // rows and keep as many as fit
    let g = opt(st, "gridcols");
    let mut digits = g.chars().filter_map(|c| c.to_digit(10)).map(|d| d as i32);
    style.set_grid_cols(digits.next().unwrap_or(4));
    style.set_grid_rows(if g.contains(" x ") { digits.next().unwrap_or(0) } else { 0 });
    // tablets, sideways: "6 columns", or 0 for as many as fit
    style.set_grid_land(opt(st, "gridtab").chars().find_map(|c| c.to_digit(10)).map(|d| d as i32).unwrap_or(0));
    style.set_icon_size(match opt(st, "iconsize").as_str() {
        "Small" => 0,
        "Large" => 2,
        _ => 1,
    });
}

/// A row is applying something: a second tap waits for it
fn busy_now() -> bool {
    crate::controller::ui_handle().map(|ui| !ui.global::<Settings>().get_busy_key().is_empty()).unwrap_or(false)
}

/// Like busy_while, and the message `work` returns shows as a toast
pub fn busy_then(key: &str, work: impl FnOnce() -> Option<String> + Send + 'static) {
    if let Some(ui) = crate::controller::ui_handle() {
        ui.global::<Settings>().set_busy_key(key.into());
    }
    std::thread::spawn(move || {
        let msg = work();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = crate::controller::ui_handle() {
                ui.global::<Settings>().set_busy_key("".into());
                if let Some(m) = msg {
                    toast(&ui, &m);
                }
                refresh(&ui);
            }
        });
    });
}

/// A row applying a change: the wheel turns until `work` is done, then the
/// readings (clock, cores, memory) are taken again and the page redrawn
pub fn busy_while(key: &str, work: impl FnOnce() + Send + 'static) {
    if let Some(ui) = crate::controller::ui_handle() {
        ui.global::<Settings>().set_busy_key(key.into());
    }
    std::thread::spawn(move || {
        let t = std::time::Instant::now();
        work();
        // the wheel turns for at least most of a second: a quick helper call
        // made it flash too fast to see (overclock, deep sleep)
        if let Some(rest) = std::time::Duration::from_millis(900).checked_sub(t.elapsed()) {
            std::thread::sleep(rest);
        }
        let _ = slint::invoke_from_event_loop(|| {
            if let Some(ui) = crate::controller::ui_handle() {
                crate::controller::refresh_hw_now(&ui);
                ui.global::<Settings>().set_busy_key("".into());
                refresh(&ui);
            }
        });
    });
}
