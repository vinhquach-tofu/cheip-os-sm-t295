//! Gadgets & PC Companion controller:
//! - USB HID Macro Deck, Numpad & Touchpad (/dev/hidg0, /dev/hidg1)
//! - Wi-Fi Web File Drop server toggle + USB Wi-Fi Tethering
//! - Live PC Sensor Panel & Media Remote (/run/cheip-pc-stats.json, /run/cheip-pc-cmd.json)
//! - Secondary Monitor fullscreen browser client launcher
//! - Legitimate Home Network Diagnostics: Wi-Fi Channel/Signal Analyzer, LAN Scanner, Ping, Wake-on-LAN, Saved Wi-Fi Share
//! - E-Reader mode preset & StandBy / Photo Frame helpers

use crate::controller::{self, remember, shared, toast, toast_any, ui_handle, Shared};
use crate::{AppWindow, GadgetsG, LanHostRow, Shell, Sys, WifiScanRow};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::HashMap;
use std::path::Path;

/// Map macro/numpad button id -> (USB HID modifier byte, HID keyboard usage code)
pub fn hid_macro_code(id: &str) -> Option<(u8, u8)> {
    const CTRL: u8 = 0x01;
    const SHIFT: u8 = 0x02;
    const ALT: u8 = 0x04;
    const GUI: u8 = 0x08;
    Some(match id {
        "copy" => (CTRL, 0x06),
        "paste" => (CTRL, 0x19),
        "undo" => (CTRL, 0x1d),
        "shot" => (GUI | SHIFT, 0x16),
        "prev" => (CTRL, 0x50),
        "play" => (0, 0x2c),
        "next" => (CTRL, 0x4f),
        "volup" => (0, 0x80),
        "voldown" => (0, 0x81),
        "mute" => (CTRL | SHIFT, 0x10),
        "alttab" => (ALT, 0x2b),
        "taskmgr" => (CTRL | SHIFT, 0x29),
        "term" => (GUI, 0x1b),
        "lock" => (GUI, 0x0f),
        "kp_0" => (0, 0x62),
        "kp_1" => (0, 0x59),
        "kp_2" => (0, 0x5a),
        "kp_3" => (0, 0x5b),
        "kp_4" => (0, 0x5c),
        "kp_5" => (0, 0x5d),
        "kp_6" => (0, 0x5e),
        "kp_7" => (0, 0x5f),
        "kp_8" => (0, 0x60),
        "kp_9" => (0, 0x61),
        "kp_dot" => (0, 0x63),
        "kp_enter" => (0, 0x58),
        "kp_bs" => (0, 0x2a),
        "kp_div" => (0, 0x54),
        "kp_mul" => (0, 0x55),
        "kp_minus" => (0, 0x56),
        _ => return None,
    })
}

const PC_STATS_PATH: &str = "/run/cheip/pc-stats.json";
const PC_CMD_PATH: &str = "/run/cheip/pc-cmd.json";

#[cfg(all(feature = "native", unix))]
fn open_hid_nonblock(path: &str) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()
}

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::{Relaxed, SeqCst}};
static HELD_MODS: AtomicU8 = AtomicU8::new(0);
static HELD_BUTTONS: AtomicU8 = AtomicU8::new(0);
static DRAG_LOCK: AtomicBool = AtomicBool::new(false);
// Normalized slider values (0..1) stored as f32 bits.
static SENS: AtomicU32 = AtomicU32::new(0x3e19999a);
static SCROLL: AtomicU32 = AtomicU32::new(0x3e4ccccd);
static POINTER: std::sync::Mutex<Pointer> = std::sync::Mutex::new(Pointer { x: 0.0, y: 0.0, scroll: 0.0 });
static LAST_TAP: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

fn keyboard_usage(label: &str) -> Option<u8> {
    if let [c @ b'A'..=b'Z'] = label.as_bytes() { return Some(*c - b'A' + 4); }
    if let [c @ b'a'..=b'z'] = label.as_bytes() { return Some(*c - b'a' + 4); }
    if let [c @ b'1'..=b'9'] = label.as_bytes() { return Some(*c - b'1' + 30); }
    if let Some(f) = label.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=12).contains(n)) {
        return Some(57 + f);
    }
    Some(match label {
        "0" => 39, "Enter" => 40, "Esc" => 41, "Backspace" => 42, "Tab" => 43, "Space" => 44,
        "-" => 45, "=" => 46, "[" => 47, "]" => 48, "\\" => 49, ";" => 51, "'" => 52, "`" => 53,
        "," => 54, "." => 55, "/" => 56, "Caps" => 57, "PrtSc" => 70, "Scroll" => 71, "Pause" => 72,
        "Ins" => 73, "Home" => 74, "PgUp" => 75, "Del" => 76, "End" => 77, "PgDn" => 78,
        "→" => 79, "←" => 80, "↓" => 81, "↑" => 82, "Num" => 83, "Menu" => 101,
        _ => return None,
    })
}

fn publish_mods(ui: &AppWindow, mods: u8) {
    let g = ui.global::<GadgetsG>();
    g.set_hid_mods(mods as i32);
    g.set_hid_ctrl(mods & 1 != 0);
    g.set_hid_shift(mods & 2 != 0);
    g.set_hid_alt(mods & 4 != 0);
    g.set_hid_gui(mods & 8 != 0);
}

#[derive(Default)]
struct Pointer { x: f32, y: f32, scroll: f32 }
impl Pointer {
    fn motion(&mut self, x: f32, y: f32, sensitivity: f32) -> (i32, i32) {
        let gain = sensitivity.clamp(0.5, 4.0) * (1.0 + ((x.hypot(y) - 3.0) / 14.0).clamp(0.0, 1.75));
        self.x += x * gain;
        self.y += y * gain;
        let step = (self.x as i32, self.y as i32);
        self.x -= step.0 as f32;
        self.y -= step.1 as f32;
        step
    }
}

enum Report { Key(u8, u8), Click(u8, u8), Mouse(u8, i32, i32, i8), Reset }

#[cfg(all(feature = "native", unix))]
fn send_report(file: &mut Option<std::fs::File>, path: &str, data: &[u8]) -> bool {
    use std::io::{ErrorKind, Write};
    for _ in 0..20 {
        if file.is_none() { *file = open_hid_nonblock(path); }
        let Some(f) = file.as_mut() else { return false };
        match f.write(data) {
            Ok(n) if n == data.len() => return true,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::WouldBlock => (),
            _ => *file = None,
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    *file = None;
    false
}

// All motion and button edges share one ordered worker. In particular a
// queued drag sample retains the mask from the time the finger moved.
#[cfg(all(feature = "native", unix))]
fn hid_send(report: Report) -> bool {
    use std::sync::{OnceLock, mpsc};
    static TX: OnceLock<mpsc::Sender<Report>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut kbd, mut mouse) = (None, None);
            let (kp, mp) = ("/dev/hidg0", "/dev/hidg1");
            while let Ok(event) = rx.recv() {
                let ok = match event {
                    Report::Key(m, k) => {
                        let down = send_report(&mut kbd, kp, &[m,0,k,0,0,0,0,0]);
                        let up = send_report(&mut kbd, kp, &[0;8]);
                        down && up
                    }
                    Report::Click(down, up) => {
                        let a = send_report(&mut mouse, mp, &[down,0,0,0]);
                        std::thread::sleep(std::time::Duration::from_millis(25));
                        let b = send_report(&mut mouse, mp, &[up,0,0,0]);
                        a && b
                    }
                    Report::Mouse(mask, mut x, mut y, wheel) => loop {
                        let (sx, sy) = (x.clamp(-127,127), y.clamp(-127,127));
                        if !send_report(&mut mouse, mp, &[mask, sx as u8, sy as u8, wheel as u8]) { break false; }
                        x -= sx;
                        y -= sy;
                        if x == 0 && y == 0 { break true; }
                    },
                    Report::Reset => {
                        let _ = send_report(&mut kbd, kp, &[0;8]);
                        let _ = send_report(&mut mouse, mp, &[0;4]);
                        kbd = None;
                        mouse = None;
                        true
                    }
                };
                if !ok {
                    HELD_BUTTONS.store(0, SeqCst);
                    HELD_MODS.store(0, SeqCst);
                    DRAG_LOCK.store(false, SeqCst);
                    while rx.try_recv().is_ok() {}
                    let _ = send_report(&mut mouse, mp, &[0;4]);
                    let _ = send_report(&mut kbd, kp, &[0;8]);
                    let _ = slint::invoke_from_event_loop(|| {
                        if let Some(ui) = ui_handle() {
                            let gg = ui.global::<GadgetsG>();
                            gg.set_hid_drag(false);
                            publish_mods(&ui, 0);
                            gg.set_hid_status("USB HID write failed \u{00b7} reconnect the cable".into());
                        }
                    });
                }
            }
        });
        tx
    });
    tx.send(report).is_ok()
}

#[cfg(not(all(feature = "native", unix)))]
fn hid_send(_: Report) -> bool { false }

fn write_hid_kbd(modifier: u8, key: u8) -> bool {
    Path::new("/dev/hidg0").exists() && hid_send(Report::Key(modifier, key))
}

fn queue_hid_mouse_move(dx: i32, dy: i32) {
    if dx != 0 || dy != 0 { hid_send(Report::Mouse(HELD_BUTTONS.load(SeqCst), dx, dy, 0)); }
}

fn hid_gain() -> f32 {
    0.5 + f32::from_bits(SENS.load(Relaxed)).clamp(0.0, 1.0) * 3.5
}

fn hid_scroll_gain() -> f32 {
    0.5 + f32::from_bits(SCROLL.load(Relaxed)).clamp(0.0, 1.0) * 2.5
}

fn queue_hid_scroll(notches: i32) {
    if notches != 0 {
        hid_send(Report::Mouse(HELD_BUTTONS.load(SeqCst), 0, 0, notches.clamp(-10, 10) as i8));
    }
}

fn queue_hid_click(btn: u8) {
    let b = btn & 0x07;
    if b == 0 { return; }
    if b == 1 && DRAG_LOCK.load(SeqCst) {
        DRAG_LOCK.store(false, SeqCst);
        HELD_BUTTONS.fetch_and(!1, SeqCst);
        hid_send(Report::Mouse(HELD_BUTTONS.load(SeqCst), 0, 0, 0));
        if let Some(ui) = ui_handle() {
            ui.global::<GadgetsG>().set_hid_drag(false);
        }
        return;
    }
    let held = HELD_BUTTONS.load(SeqCst);
    hid_send(Report::Click(held | b, held & !b));
}

fn set_hid_drag(on: bool) {
    let was = DRAG_LOCK.swap(on, SeqCst);
    if on && !was {
        HELD_BUTTONS.fetch_or(1, SeqCst);
        hid_send(Report::Mouse(HELD_BUTTONS.load(SeqCst), 0, 0, 0));
    } else if !on && was {
        HELD_BUTTONS.fetch_and(!1, SeqCst);
        hid_send(Report::Mouse(HELD_BUTTONS.load(SeqCst), 0, 0, 0));
    }
    if let Some(ui) = ui_handle() {
        ui.global::<GadgetsG>().set_hid_drag(DRAG_LOCK.load(SeqCst));
    }
}

fn touchpad_tap() {
    let now = std::time::Instant::now();
    let mut last = LAST_TAP.lock().unwrap_or_else(|e| e.into_inner());
    let double = last.is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(350));
    *last = if double { None } else { Some(now) };
    drop(last);
    if DRAG_LOCK.load(SeqCst) {
        set_hid_drag(false);
    } else if double {
        set_hid_drag(true);
    } else {
        queue_hid_click(1);
    }
}

fn touchpad_scroll(dy: i32) {
    let step = 36.0 / hid_scroll_gain();
    let notches = {
        let mut p = POINTER.lock().unwrap_or_else(|e| e.into_inner());
        p.scroll += dy as f32;
        let mut n = 0i32;
        while p.scroll >= step { p.scroll -= step; n -= 1; }
        while p.scroll <= -step { p.scroll += step; n += 1; }
        n
    };
    queue_hid_scroll(notches);
}

/// Parse `nmcli -t -f IN-USE,SSID,CHAN,FREQ,SIGNAL,SECURITY dev wifi list` output
/// into structured rows with band (2.4 / 5 GHz), approx dBm, and channel congestion.
pub fn parse_wifi_scan(raw: &str) -> (Vec<WifiScanRow>, String) {
    let mut entries: Vec<(bool, String, String, String, i32, String)> = Vec::new();
    let mut chan_counts: HashMap<String, usize> = HashMap::new();

    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // nmcli -t escapes literal ':' in SSID as '\:'; split unescaped ':'
        let mut fields = Vec::new();
        let mut cur = String::new();
        let mut esc = false;
        for ch in line.chars() {
            if esc {
                cur.push(ch);
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == ':' {
                fields.push(std::mem::take(&mut cur));
            } else {
                cur.push(ch);
            }
        }
        fields.push(cur);
        if fields.len() < 5 {
            continue;
        }
        let active = fields[0].trim() == "*";
        let ssid = if fields[1].trim().is_empty() { "<Hidden>".to_string() } else { fields[1].trim().to_string() };
        let chan = fields[2].trim().to_string();
        let freq_mhz: i32 = fields[3].split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(2412);
        let band = if freq_mhz >= 4900 { "5G" } else { "2.4G" }.to_string();
        let signal: i32 = fields[4].trim().parse().unwrap_or(0).clamp(0, 100);
        let security = fields.get(5).map(|s| s.trim().to_string()).unwrap_or_default();
        if !chan.is_empty() {
            *chan_counts.entry(chan.clone()).or_insert(0) += 1;
        }
        entries.push((active, ssid, band, chan, signal, security));
    }

    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.4.cmp(&a.4)));
    let total = entries.len();
    let best_24 = ["1", "6", "11"]
        .iter()
        .min_by_key(|c| chan_counts.get(**c).copied().unwrap_or(0))
        .copied()
        .unwrap_or("1");
    let rows: Vec<WifiScanRow> = entries
        .into_iter()
        .take(24)
        .map(|(active, ssid, band, chan, signal, security)| {
            let dbm = -100 + (signal / 2);
            let cnt = chan_counts.get(&chan).copied().unwrap_or(1);
            let crowded = if cnt >= 4 {
                format!("{cnt} APs (busy)")
            } else if cnt >= 2 {
                format!("{cnt} APs")
            } else {
                "Clear".to_string()
            };
            WifiScanRow {
                ssid: ssid.into(),
                band: band.into(),
                chan: chan.into(),
                signal,
                dbm: format!("{dbm} dBm").into(),
                security: security.into(),
                active,
                crowded: crowded.into(),
            }
        })
        .collect();
    let summary = format!("{total} networks · cleanest 2.4 GHz: Ch {best_24}");
    (rows, summary)
}

/// Parse `ip neigh` formatted output `IP|MAC|STATE`
pub fn parse_lan_hosts(raw: &str) -> Vec<LanHostRow> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let parts: Vec<&str> = line.trim().split('|').collect();
        if parts.len() >= 2 && !parts[0].is_empty() {
            out.push(LanHostRow {
                ip: parts[0].into(),
                mac: parts[1].to_uppercase().into(),
                state: parts.get(2).copied().unwrap_or("REACHABLE").into(),
            });
        }
    }
    out
}

pub fn local_wifi_ip() -> String {
    #[cfg(feature = "native")]
    {
        if let Ok(out) = std::process::Command::new("ip").args(["-4", "-o", "addr", "show", "dev", "wlan0"]).output() {
            let txt = String::from_utf8_lossy(&out.stdout);
            if let Some(ip) = txt.split_whitespace().nth(3).and_then(|c| c.split('/').next()) {
                return ip.to_string();
            }
        }
    }
    String::new()
}

pub fn cpu_temp_c() -> Option<i32> {
    let mut max_mc = 0i32;
    let Ok(dir) = std::fs::read_dir("/sys/class/thermal") else { return None };
    for e in dir.flatten() {
        let p = e.path();
        let ty = std::fs::read_to_string(p.join("type")).unwrap_or_default().to_lowercase();
        if ty.contains("cpu") {
            if let Ok(v) = std::fs::read_to_string(p.join("temp")).unwrap_or_default().trim().parse::<i32>() {
                max_mc = max_mc.max(v);
            }
        }
    }
    (max_mc > 0).then(|| max_mc / 1000)
}

/// Fast pure-sysfs hardware telemetry for the Tinkerer Lab (no fork/exec).
/// Returns (cpu_line, gpu_line, bat_line, governor).
pub fn read_local_telemetry() -> (String, String, String, String) {
    let gov = std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "schedutil".into());
    let cur_khz: i64 = std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    let max_khz: i64 = std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    let mut online = 1u32;
    for i in 1..8 {
        if let Ok(s) = std::fs::read_to_string(format!("/sys/devices/system/cpu/cpu{i}/online")) {
            if s.trim() == "1" {
                online += 1;
            }
        }
    }
    let mut cpu_t = 0i32;
    let mut gpu_t = 0i32;
    let mut bat_t = 0i32;
    if let Ok(rd) = std::fs::read_dir("/sys/class/thermal") {
        for e in rd.flatten() {
            let p = e.path();
            let ty = std::fs::read_to_string(p.join("type")).unwrap_or_default().to_lowercase();
            let tv = std::fs::read_to_string(p.join("temp")).ok().and_then(|s| s.trim().parse::<i32>().ok()).unwrap_or(0) / 1000;
            if ty.contains("cpu") {
                cpu_t = cpu_t.max(tv);
            } else if ty.contains("gpu") {
                gpu_t = gpu_t.max(tv);
            } else if ty.contains("bat") {
                bat_t = tv;
            }
        }
    }
    let mut gpu_mhz = 0i64;
    if let Ok(rd) = std::fs::read_dir("/sys/class/devfreq") {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.contains("gpu") || n.contains("kgsl") || n.contains("adreno") {
                if let Ok(v) = std::fs::read_to_string(e.path().join("cur_freq")).unwrap_or_default().trim().parse::<i64>() {
                    gpu_mhz = v / 1_000_000;
                    break;
                }
            }
        }
    }
    let mut bat_line = "Battery sysfs unavailable".to_string();
    if let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") {
        for e in rd.flatten() {
            let p = e.path();
            if std::fs::read_to_string(p.join("type")).unwrap_or_default().trim() != "Battery" {
                continue;
            }
            let mv = std::fs::read_to_string(p.join("voltage_now")).ok().and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0) / 1000;
            let ma = std::fs::read_to_string(p.join("current_now")).ok().and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0) / 1000;
            let chg_now = std::fs::read_to_string(p.join("charge_now")).ok().and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0) / 1000;
            let chg_full = std::fs::read_to_string(p.join("charge_full")).ok().and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0) / 1000;
            let st = std::fs::read_to_string(p.join("status")).unwrap_or_default().trim().to_string();
            let mw = (mv * ma.abs()) / 1000;
            bat_line = if chg_full > 0 {
                format!("{:.2}V · {} mA ({:.2}W) · {chg_now}/{chg_full} mAh · {bat_t}°C ({st})", mv as f64 / 1000.0, ma, mw as f64 / 1000.0)
            } else {
                format!("{:.2}V · {} mA · {bat_t}°C ({st})", mv as f64 / 1000.0, ma)
            };
            break;
        }
    }
    let cpu_line = format!("{} cores · {} / {} MHz · {}°C ({gov})", online, cur_khz / 1000, max_khz / 1000, cpu_t);
    let gpu_line = format!("Adreno 504 · {gpu_mhz} MHz · {gpu_t}°C");
    (cpu_line, gpu_line, bat_line, gov)
}

/// Parse `cheip-helper android status-info` output: STATE|GPU|RAMMODE|ADB|DPI|IP|PKGS
pub fn parse_android_status(raw: &str) -> Option<(String, bool, bool, bool, i32, String, String)> {
    let line = raw.lines().next()?.trim();
    let p: Vec<&str> = line.split('|').collect();
    if p.len() < 7 {
        return None;
    }
    let state = match p[0] {
        "RUNNING" => "Running",
        "FROZEN" => "Sleeping (Frozen)",
        "STOPPED" => "Stopped",
        other => other,
    }
    .to_string();
    let gpu = p[1] == "gpu";
    let full_ram = p[2] == "full";
    let adb = p[3] == "on";
    let dpi = p[4].parse::<i32>().unwrap_or(213);
    let ip = p[5].to_string();
    let pkgs = p[6].to_string();
    Some((state, gpu, full_ram, adb, dpi, ip, pkgs))
}

/// Parse `cheip-helper net port-scan` output (`PORT|SERVICE` lines) into compact display text.
pub fn parse_port_scan(raw: &str) -> String {
    let mut open = Vec::new();
    for line in raw.lines() {
        let Some((p, svc)) = line.trim().split_once('|') else { continue };
        if p == "NONE" {
            return svc.to_string();
        }
        open.push(format!("{p}/{svc}"));
    }
    if open.is_empty() {
        "No common TCP ports open".into()
    } else {
        format!("Open ({}): {}", open.len(), open.join(" · "))
    }
}

/// Validate a safe AT command before passing to cheip-helper.
pub fn valid_at_cmd(cmd: &str) -> bool {
    let s = cmd.trim();
    s.len() >= 2
        && s.len() <= 62
        && s[..2].eq_ignore_ascii_case("AT")
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '?' | '=' | ',' | ':' | '"' | '*' | '#' | ' ' | '-'))
}

/// List local `.apk`, `.xapk`, and `.apks` files in ~/Downloads (for 1-tap sideloading).
fn list_download_apks() -> Vec<SharedString> {
    let Some(home) = std::env::var_os("HOME") else { return Vec::new() };
    let dl = Path::new(&home).join("Downloads");
    let Ok(rd) = std::fs::read_dir(dl) else { return Vec::new() };
    let mut files: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let low = name.to_lowercase();
            if (low.ends_with(".apk") || low.ends_with(".xapk") || low.ends_with(".apks")) && e.path().is_file() {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    files.sort();
    files.into_iter().take(20).map(SharedString::from).collect()
}

fn mirror_url_from_ip(_wip: &str) -> String {
    "USB: http://172.16.42.1:8081/mirror".into()
}

fn usb_peer() -> Option<String> {
    let iface = std::fs::read_to_string("/sys/kernel/config/usb_gadget/cheip/functions/ncm.cheip/ifname").ok()?;
    let list = std::process::Command::new("ip").args(["neigh", "show", "dev", iface.trim()]).output().ok()?;
    let mut best = None;
    let mut failed = Vec::new();
    for line in String::from_utf8_lossy(&list.stdout).lines() {
        let Some(ip) = line.split_whitespace().next().and_then(|s| s.parse::<std::net::Ipv4Addr>().ok()) else { continue };
        if !matches!(ip.octets(), [172, 16, 42, 2..=254]) { continue; }
        let priority = match line.split_whitespace().last() {
            Some("REACHABLE" | "PERMANENT") => 3,
            Some("DELAY" | "PROBE") => 2,
            Some("STALE") => 1,
            _ => { failed.push(ip); continue; }
        };
        best = best.max(Some((priority, ip)));
    }
    if let Some((_, ip)) = best { return Some(ip.to_string()); }
    // BusyBox udhcpd: 8-byte timestamp then 36-byte records. Never
    // redirect a user to a failed neighbor or guess among multiple leases.
    let leases = std::fs::read("/run/cheip-udhcpd.leases").ok()?;
    let mut valid = leases.get(8..)?.chunks_exact(36).filter_map(|row| {
        let ip = std::net::Ipv4Addr::new(row[4], row[5], row[6], row[7]);
        (matches!(ip.octets(), [172, 16, 42, 2..=254]) && !failed.contains(&ip)).then_some(ip)
    });
    let ip = valid.next()?;
    valid.next().is_none().then(|| ip.to_string())
}

static DISPLAY_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DISPLAY: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

fn display_active(ui: &AppWindow) -> bool {
    let sh = ui.global::<Shell>();
    sh.get_app_open() && sh.get_app_id().as_str() == "gadgets" && !sh.get_screen_off()
        && sh.get_screen() != crate::ScreenId::Lock && ui.global::<GadgetsG>().get_tab() == 1
}

fn end_display(ui: &AppWindow, status: &str) {
    DISPLAY_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if let Some(mut child) = DISPLAY.lock().unwrap().take() {
        let _ = child.kill();
        std::thread::spawn(move || { let _ = child.wait(); });
    }
    let g = ui.global::<GadgetsG>();
    g.set_pc_display_on(false);
    g.set_pc_display_playing(false);
    g.set_pc_frame(slint::Image::default());
    g.set_pc_display_status(status.into());
}

fn watch_display(ui: &AppWindow, id: u64) {
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(400), move || {
        let Some(ui) = weak.upgrade() else { return };
        if DISPLAY_ID.load(std::sync::atomic::Ordering::SeqCst) != id { return; }
        if display_active(&ui) { watch_display(&ui, id); } else { end_display(&ui, "USB display off"); }
    });
}

fn display_stream(id: u64, mut input: std::process::ChildStdout, mut ack: std::process::ChildStdin) -> std::io::Result<()> {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering::SeqCst;
    let mut header = [0u8; 4];
    input.read_exact(&mut header)?;
    if &header != b"USB1" { return Err(std::io::ErrorKind::InvalidData.into()); }
    let _ = slint::invoke_from_event_loop(move || {
        if DISPLAY_ID.load(SeqCst) == id {
            if let Some(ui) = ui_handle() {
                ui.global::<GadgetsG>().set_pc_display_status("Waiting on USB · TCP 5600 · 2 minutes".into());
            }
        }
    });
    while DISPLAY_ID.load(SeqCst) == id {
        input.read_exact(&mut header)?;
        let w = u16::from_be_bytes([header[0], header[1]]) as u32;
        let h = u16::from_be_bytes([header[2], header[3]]) as u32;
        if w.min(h) < 16 || w.max(h) > 1280 || w*h > 1280*800 { return Err(std::io::ErrorKind::InvalidData.into()); }
        let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(w, h);
        input.read_exact(pixels.make_mut_bytes())?;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            if DISPLAY_ID.load(SeqCst) != id || !display_active(&ui) { return; }
            let g = ui.global::<GadgetsG>();
            g.set_pc_frame(slint::Image::from_rgb8(pixels));
            g.set_pc_display_playing(true);
            let _ = tx.send(());
        });
        if rx.recv_timeout(std::time::Duration::from_secs(3)).is_err() { break; }
        ack.write_all(b"K")?;
    }
    Ok(())
}

fn webdrop_url_from_ip(wip: &str) -> String {
    if !wip.is_empty() {
        format!("http://{wip}:8080  ·  USB: http://172.16.42.1:8080")
    } else {
        "USB: http://172.16.42.1:8080 (connect Wi-Fi for LAN)".into()
    }
}

fn refresh_stats(ui: &AppWindow) {
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if BUSY.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let w = ui.as_weak();
    let tab = ui.global::<GadgetsG>().get_tab();
    let live = shared().map(|s| s.borrow().live).unwrap_or(false);
    let usb_hid = ui.global::<Sys>().get_usb_hid();
    let webdrop_on = ui.global::<Sys>().get_webdrop_on();
    let mirror_on = ui.global::<Sys>().get_mirror_on();
    let op = ui.global::<crate::Phone>().get_modem_label().to_string();
    let net_ty = ui.global::<Sys>().get_cell_tech().to_string();
    let sig = ui.global::<Sys>().get_cell_bars();
    crate::bg(move || {
        let hid_ready = tab == 0 && Path::new("/dev/hidg0").exists();
        let temp = if tab == 5 || tab == 4 { cpu_temp_c().map(|c| format!("{c}°C")) } else { None };
        let need_ip = matches!(tab, 1 | 2 | 4);
        let ip = if need_ip { local_wifi_ip() } else { String::new() };
        let wurl = if webdrop_on && need_ip { webdrop_url_from_ip(&ip) } else { String::new() };
        let murl = if mirror_on && need_ip { mirror_url_from_ip(&ip) } else { String::new() };
        let peer = if tab == 1 && live { usb_peer() } else { None };
        let mirror_alive = tab == 1 && live && crate::system::helper_out(&["mirror", "status"])
            .is_some_and(|s| s.trim() == "running");
        let telem = if tab == 4 { Some(read_local_telemetry()) } else { None };
        let and_installed = !live || crate::system::waydroid_installed();
        let apks = if tab == 3 && and_installed { Some(list_download_apks()) } else { None };
        let and_info = if tab == 3 && live && and_installed {
            crate::system::helper_out(&["android", "status-info"]).and_then(|s| parse_android_status(&s))
        } else {
            None
        };
        let hs_info = if tab == 2 && live {
            crate::system::helper_out(&["hotspot", "status"])
        } else {
            None
        };
        let pc = if tab == 1 {
            std::fs::read_to_string(PC_STATS_PATH)
                .ok()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                .map(|v| {
                    let now = chrono::Utc::now().timestamp();
                    let ts = v["ts"].as_i64().unwrap_or(0);
                    let fresh = now.saturating_sub(ts) <= 15;
                    let cpu = v["cpu"].as_f64().map(|n| format!("{n:.0}%")).unwrap_or_else(|| "--".into());
                    let ct = v["cpu_temp"].as_f64().map(|n| format!(" {n:.0}°")).unwrap_or_default();
                    let gpu = v["gpu"].as_f64().map(|n| format!("{n:.0}%")).unwrap_or_else(|| "--".into());
                    let gt = v["gpu_temp"].as_f64().map(|n| format!(" {n:.0}°")).unwrap_or_default();
                    let ram = v["ram"].as_f64().map(|n| format!("{n:.0}%")).unwrap_or_else(|| "--".into());
                    let fps = v["fps"].as_i64().map(|n| format!("{n}")).unwrap_or_else(|| "--".into());
                    let track = v["track"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
                    (fresh, format!("{cpu}{ct}"), format!("{gpu}{gt}"), ram, fps, track)
                })
        } else {
            None
        };
        BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = w.upgrade() else { return };
            let g = ui.global::<GadgetsG>();
            if tab == 0 {
                g.set_hid_ready(hid_ready);
                if hid_ready {
                    g.set_hid_status("Connected (/dev/hidg0 + /dev/hidg1 ready)".into());
                } else if usb_hid {
                    g.set_hid_status("Enabled · waiting for USB host / kernel f_hid".into());
                } else {
                    g.set_hid_status("Turn on USB HID to use tablet as PC Macro Deck or Touchpad".into());
                }
            }
            if tab == 1 && live {
                g.set_usb_peer(peer.unwrap_or_default().into());
                ui.global::<Sys>().set_mirror_on(mirror_alive);
                ui.global::<Sys>().set_mirror_url(if mirror_alive { mirror_url_from_ip("").into() } else { "".into() });
            }
            g.set_and_installed(and_installed);
            if !and_installed {
                g.set_and_state("Not installed".into());
            }
            if let Some(t) = temp {
                g.set_tablet_temp(t.into());
            }
            if need_ip {
                let ssh_line = if !ip.is_empty() {
                    format!("ssh cheip@172.16.42.1  ·  Wi-Fi: ssh cheip@{ip}")
                } else {
                    "ssh cheip@172.16.42.1 (USB NCM)".into()
                };
                g.set_lab_ssh(ssh_line.into());
                g.set_tablet_ip(ip.into());
            }
            if let Some((c, gp, b, gov)) = telem {
                g.set_lab_cpu(c.into());
                g.set_lab_gpu(gp.into());
                g.set_lab_bat(b.into());
                g.set_lab_gov(gov.into());
                let mline = if !op.is_empty() {
                    format!("{op} · {} · {sig}/4 bars", if net_ty.is_empty() { "SIM" } else { &net_ty })
                } else {
                    "Modem standby / searching SIM".into()
                };
                g.set_lab_modem(mline.into());
            }
            if let Some(list) = apks {
                g.set_and_apks(ModelRc::new(VecModel::from(list)));
            }
            if let Some((st, gpu, full_ram, adb, dpi, aip, pkgs)) = and_info {
                g.set_and_state(st.into());
                g.set_and_gpu(gpu);
                g.set_and_full_ram(full_ram);
                g.set_and_adb(adb);
                g.set_and_dpi(dpi);
                g.set_and_ip(aip.into());
                g.set_and_pkgs(pkgs.into());
            }
            if let Some(hs) = hs_info {
                let s = hs.trim();
                if let Some(rest) = s.strip_prefix("on|") {
                    let parts: Vec<&str> = rest.split('|').collect();
                    g.set_hotspot_on(true);
                    let ssid = parts.first().copied().unwrap_or("Cheip-TabA8");
                    let hip = parts.get(1).copied().unwrap_or("10.42.0.1");
                    let cli = parts.get(2).copied().unwrap_or("0");
                    g.set_hotspot_status(format!("ON · {ssid} ({hip}) · {cli} client(s)").into());
                } else {
                    g.set_hotspot_on(false);
                    g.set_hotspot_status("Off · Share tablet 4G LTE over Wi-Fi AP".into());
                }
            }
            if need_ip && ui.global::<Sys>().get_webdrop_on() {
                ui.global::<Sys>().set_webdrop_url(wurl.into());
            }
            if need_ip && ui.global::<Sys>().get_mirror_on() {
                ui.global::<Sys>().set_mirror_url(murl.into());
            }
            if let Some((fresh, cpu, gpu, ram, fps, track)) = pc {
                g.set_pc_online(fresh);
                g.set_pc_cpu(cpu.into());
                g.set_pc_gpu(gpu.into());
                g.set_pc_ram(ram.into());
                g.set_pc_fps(fps.into());
                if let Some(tr) = track {
                    g.set_pc_track(tr.into());
                }
            }
        });
    });
}

pub fn wire(ui: &AppWindow, st: &Shared) {
    let g = ui.global::<GadgetsG>();
    {
        let s = st.borrow();
        let sens = s.store.data.prefs.get("hid_sensitivity").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.15).clamp(0.0, 1.0);
        SENS.store(sens.to_bits(), Relaxed);
        g.set_hid_sensitivity(sens);
        let scroll = s.store.data.prefs.get("hid_scroll").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.2).clamp(0.0, 1.0);
        SCROLL.store(scroll.to_bits(), Relaxed);
        g.set_hid_scroll(scroll);
        publish_mods(ui, 0);
        g.set_hid_drag(false);
        if let Some(url) = s.store.data.prefs.get("monitor_url").filter(|u| !(u.starts_with("http://172.16.42.") && u.ends_with(":3131"))) {
            g.set_monitor_url(url.clone().into());
        }
        if let Some(mac) = s.store.data.prefs.get("wol_mac") {
            g.set_wol_mac(mac.clone().into());
        }
        if let Some(ssid) = s.store.data.prefs.get("hotspot_ssid") {
            g.set_hotspot_ssid(ssid.clone().into());
        }
        let sysg = ui.global::<Sys>();
        sysg.set_usb_hid(Path::new("/var/lib/cheip/usb-hid").exists());
        sysg.set_usb_tether(Path::new("/var/lib/cheip/usb-tether").exists());
        let wd_alive = std::fs::read_to_string("/run/cheip-webdrop.pid")
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(|pid| Path::new(&format!("/proc/{pid}")).exists())
            .unwrap_or(false);
        if wd_alive {
            sysg.set_webdrop_on(true);
            sysg.set_webdrop_url(webdrop_url_from_ip(&local_wifi_ip()).into());
        }
    }

    let w = ui.as_weak();
    g.on_refresh_stats(move || {
        if let Some(ui) = w.upgrade() {
            refresh_stats(&ui);
        }
    });

    // USB HID Gadget toggle
    let w = ui.as_weak();
    g.on_toggle_hid(move |on| {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        ui.global::<Sys>().set_usb_hid(on);
        remember("usb_hid", if on { "1" } else { "0" }.into());
        if !on {
            HELD_MODS.store(0, SeqCst);
            HELD_BUTTONS.store(0, SeqCst);
            DRAG_LOCK.store(false, SeqCst);
            LAST_TAP.lock().unwrap_or_else(|e| e.into_inner()).take();
            hid_send(Report::Reset);
            let gg = ui.global::<GadgetsG>();
            publish_mods(&ui, 0);
            gg.set_hid_drag(false);
        }
        if !live {
            ui.global::<GadgetsG>().set_hid_status(if on { "USB HID active (demo)" } else { "USB HID off" }.into());
            return;
        }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["usb", "hid", if on { "on" } else { "off" }]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    if !ok && on {
                        ui.global::<Sys>().set_usb_hid(false);
                        toast(&ui, "USB HID needs kernel with CONFIG_USB_CONFIGFS_F_HID");
                    } else {
                        toast(&ui, if on { "USB HID PC mode enabled" } else { "USB HID PC mode off" });
                    }
                    refresh_stats(&ui);
                }
            });
        });
    });

    // Macro Deck & Numpad keypresses
    g.on_hid_macro(|id| {
        let Some((m, k)) = hid_macro_code(id.as_str()) else { return };
        if !write_hid_kbd(m, k) {
            toast_any("Enable USB HID mode & connect USB cable to PC");
        }
    });

    // Sticky modifiers (Ctrl=1, Shift=2, Alt=4, GUI=8): the next key consumes them.
    let w = ui.as_weak();
    g.on_hid_mod(move |bit| {
        let b = (bit as u8) & 0x0f;
        let now = HELD_MODS.fetch_xor(b, SeqCst) ^ b;
        if let Some(ui) = w.upgrade() {
            publish_mods(&ui, now);
        }
    });
    g.on_hid_key(|label| {
        let Some(k) = keyboard_usage(label.as_str()) else { return };
        let m = HELD_MODS.swap(0, SeqCst);
        if let Some(ui) = ui_handle() {
            publish_mods(&ui, 0);
        }
        if !write_hid_kbd(m, k) {
            toast_any("Enable USB HID mode & connect USB cable to PC");
        }
    });

    // USB Touchpad: accelerated float deltas with remainder, ordered HID worker.
    g.on_hid_mouse_move(|dx, dy| {
        let (mx, my) = {
            let mut p = POINTER.lock().unwrap_or_else(|e| e.into_inner());
            p.motion(dx as f32, dy as f32, hid_gain())
        };
        queue_hid_mouse_move(mx, my);
    });
    g.on_hid_mouse_click(|btn| {
        queue_hid_click((btn as u8) & 0x07);
    });
    g.on_hid_mouse_scroll(|delta| {
        queue_hid_scroll(delta.clamp(-10, 10));
    });
    g.on_hid_touchpad_tap(|| {
        touchpad_tap();
    });
    g.on_hid_touchpad_scroll(|dy| {
        touchpad_scroll(dy);
    });
    g.on_hid_set_drag(|on| {
        set_hid_drag(on);
    });
    g.on_hid_sensitivity_changed(|v| {
        let v = v.clamp(0.0, 1.0);
        SENS.store(v.to_bits(), Relaxed);
        remember("hid_sensitivity", format!("{v:.3}"));
    });
    g.on_hid_scroll_changed(|v| {
        let v = v.clamp(0.0, 1.0);
        SCROLL.store(v.to_bits(), Relaxed);
        remember("hid_scroll", format!("{v:.3}"));
    });

    // Wi-Fi AirDrop-style Web File Drop toggle
    let w = ui.as_weak();
    g.on_toggle_webdrop(move |on| {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        ui.global::<Sys>().set_webdrop_on(on);
        if on {
            let cached_ip = ui.global::<GadgetsG>().get_tablet_ip().to_string();
            ui.global::<Sys>().set_webdrop_url(webdrop_url_from_ip(&cached_ip).into());
        } else {
            ui.global::<Sys>().set_webdrop_url("".into());
        }
        if !live {
            return;
        }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["webdrop", if on { "start" } else { "stop" }]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    if !ok && on {
                        ui.global::<Sys>().set_webdrop_on(false);
                        toast(&ui, "Could not start Web File Drop server");
                    } else {
                        toast(&ui, if on { "Web File Drop running on port 8080" } else { "Web File Drop stopped (0 MB RAM)" });
                    }
                    refresh_stats(&ui);
                }
            });
        });
    });

    // Tab -> PC Live Screen Mirror & Remote Control toggle (0 MB RAM when stopped)
    let w = ui.as_weak();
    g.on_toggle_mirror(move |on| {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        ui.global::<Sys>().set_mirror_on(on);
        if on {
            let cached_ip = ui.global::<GadgetsG>().get_tablet_ip().to_string();
            ui.global::<Sys>().set_mirror_url(mirror_url_from_ip(&cached_ip).into());
        } else {
            ui.global::<Sys>().set_mirror_url("".into());
        }
        if !live {
            return;
        }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["mirror", if on { "on" } else { "off" }]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    if !ok && on {
                        ui.global::<Sys>().set_mirror_on(false);
                        toast(&ui, "Could not start Live Screen Mirror");
                    } else {
                        toast(&ui, if on { "Live Mirror ON: http://172.16.42.1:8081/mirror" } else { "Live Mirror stopped (0 MB RAM)" });
                    }
                    refresh_stats(&ui);
                }
            });
        });
    });

    // The child runs as the shell user. It owns only one USB connection;
    // direct RGB delivery avoids an untracked Wayland toplevel.
    let w = ui.as_weak();
    g.on_launch_pc_display(move || {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            toast(&ui, "USB display requires a connected tablet");
            return;
        }
        use std::process::{Command, Stdio};
        use std::sync::atomic::Ordering::SeqCst;
        if ui.global::<GadgetsG>().get_pc_display_on() { return; }
        let Ok(mut child) = Command::new("/usr/libexec/cheip/gtolte-pc-display").arg("stream")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn() else {
            end_display(&ui, "USB receiver missing · install the complete ROM");
            return;
        };
        let input = child.stdout.take().unwrap();
        let ack = child.stdin.take().unwrap();
        let id = DISPLAY_ID.fetch_add(1, SeqCst) + 1;
        *DISPLAY.lock().unwrap() = Some(child);
        ui.global::<GadgetsG>().set_pc_display_on(true);
        ui.global::<GadgetsG>().set_pc_display_status("Starting USB display…".into());
        watch_display(&ui, id);
        std::thread::spawn(move || {
            let _ = display_stream(id, input, ack);
            let _ = slint::invoke_from_event_loop(move || {
                if DISPLAY_ID.load(SeqCst) == id {
                    if let Some(ui) = ui_handle() {
                        end_display(&ui, "Disconnected · check USB NCM and matching PC sender");
                    }
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_stop_pc_display(move || {
        if let Some(ui) = w.upgrade() { end_display(&ui, "USB display off"); }
    });

    // 1-Tap PC sender hub starter: turns on gtolte-mirror (:8081/pc) and copies link
    let w = ui.as_weak();
    g.on_start_pc_hub(move || {
        let Some(ui) = w.upgrade() else { return };
        if !ui.global::<Sys>().get_mirror_on() {
            ui.global::<GadgetsG>().invoke_toggle_mirror(true);
        }
        controller::clip_copied("http://172.16.42.1:8081/pc");
        toast(&ui, "PC sender hub ON · Open http://172.16.42.1:8081/pc on PC (copied)");
    });

    let w = ui.as_weak();
    g.on_copy_text(move |txt| {
        let Some(ui) = w.upgrade() else { return };
        let s = txt.trim().to_string();
        if !s.is_empty() {
            controller::clip_copied(&s);
            toast(&ui, &format!("Copied: {s}"));
        }
    });

    // USB Wi-Fi Tethering toggle
    let w = ui.as_weak();
    g.on_toggle_tether(move |on| {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        ui.global::<Sys>().set_usb_tether(on);
        if !live {
            return;
        }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["usb", "tether", if on { "on" } else { "off" }]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    if !ok {
                        ui.global::<Sys>().set_usb_tether(!on);
                        toast(&ui, "USB tethering failed");
                    } else if on {
                        toast(&ui, "USB Wi-Fi tethering active");
                    } else {
                        toast(&ui, "USB Wi-Fi tethering off");
                    }
                }
            });
        });
    });

    // PC Media Remote: writes command for PC companion + sends HID key if active
    g.on_pc_media(|cmd| {
        let cmd_s = cmd.to_string();
        let label = match cmd_s.as_str() {
            "prev" => "Previous track",
            "play" => "Play / Pause",
            "next" => "Next track",
            "volup" => "Volume Up",
            "voldown" => "Volume Down",
            _ => "Media key",
        };
        crate::bg(move || {
            let _ = std::fs::create_dir_all("/run/cheip");
            let payload = serde_json::json!({
                "cmd": cmd_s,
                "ts": chrono::Utc::now().timestamp(),
            })
            .to_string();
            let _ = std::fs::write(PC_CMD_PATH, payload);
            let sent_hid = hid_macro_code(&cmd_s).is_some_and(|(m, k)| write_hid_kbd(m, k));
            if sent_hid {
                toast_any(&format!("Sent to PC: {label}"));
            } else {
                toast_any(&format!("{label} queued (enable USB HID or PC Companion)"));
            }
        });
    });

    // Secondary Monitor fullscreen client launcher (opens URL in Cheip Web)
    let w = ui.as_weak();
    g.on_open_monitor(move |url| {
        let Some(ui) = w.upgrade() else { return };
        let u = url.trim().to_string();
        if u.is_empty() {
            toast(&ui, "Enter an optional web viewer URL, or use Start USB for PC to tablet display.");
            return;
        }
        remember("monitor_url", u.clone());
        #[cfg(feature = "native")]
        {
            crate::ctl_wl::open_url(&ui, &u);
        }
        #[cfg(not(feature = "native"))]
        {
            toast(&ui, &format!("Opening {u}"));
        }
    });

    // Wi-Fi Channel & Signal Analyzer (legitimate home network diagnostics)
    let w = ui.as_weak();
    g.on_run_wifi_analyze(move || {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        let g = ui.global::<GadgetsG>();
        if !live {
            let (rows, sum) = parse_wifi_scan("*:Home_5G:36:5180 MHz:88:WPA2\n :Home_24:6:2437 MHz:72:WPA2\n :Neighbor:11:2462 MHz:41:WPA2\n");
            g.set_wifi_scan(ModelRc::new(VecModel::from(rows)));
            g.set_wifi_summary(sum.into());
            return;
        }
        g.set_wifi_scan_busy(true);
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let raw = std::process::Command::new("doas")
                .args(["/usr/libexec/cheip/cheip-helper", "net", "wifi-analyze"])
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let g = ui.global::<GadgetsG>();
                    g.set_wifi_scan_busy(false);
                    let (rows, sum) = parse_wifi_scan(&raw);
                    g.set_wifi_scan(ModelRc::new(VecModel::from(rows)));
                    g.set_wifi_summary(sum.into());
                }
            });
        });
    });

    // Home LAN Device Scanner
    let w = ui.as_weak();
    g.on_run_lan_scan(move || {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        let g = ui.global::<GadgetsG>();
        if !live {
            let rows = parse_lan_hosts("192.168.1.1|aa:bb:cc:11:22:33|REACHABLE\n192.168.1.42|de:ad:be:ef:01:02|STALE\n");
            g.set_lan_hosts(ModelRc::new(VecModel::from(rows)));
            return;
        }
        g.set_lan_scan_busy(true);
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let raw = std::process::Command::new("doas")
                .args(["/usr/libexec/cheip/cheip-helper", "net", "lan-scan"])
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let g = ui.global::<GadgetsG>();
                    g.set_lan_scan_busy(false);
                    let rows = parse_lan_hosts(&raw);
                    g.set_lan_hosts(ModelRc::new(VecModel::from(rows)));
                }
            });
        });
    });

    // Ping diagnostic
    let w = ui.as_weak();
    g.on_run_ping(move |host| {
        let Some(ui) = w.upgrade() else { return };
        let h = host.trim().to_string();
        if h.is_empty() || h.starts_with('-') || !h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':')) {
            ui.global::<GadgetsG>().set_ping_result("Enter a valid hostname or IP address".into());
            return;
        }
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_ping_result(format!("3 packets transmitted, 3 received, avg 12.4 ms ({h})").into());
            return;
        }
        ui.global::<GadgetsG>().set_ping_busy(true);
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let res = std::process::Command::new("ping")
                .args(["-c", "3", "-W", "2", &h])
                .output()
                .ok()
                .map(|o| {
                    let s = String::from_utf8_lossy(&o.stdout);
                    let summary: Vec<&str> = s.lines().rev().take(2).collect();
                    if summary.is_empty() {
                        "Host unreachable".to_string()
                    } else {
                        summary.into_iter().rev().collect::<Vec<_>>().join(" · ")
                    }
                })
                .unwrap_or_else(|| "Ping failed".into());
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let g = ui.global::<GadgetsG>();
                    g.set_ping_busy(false);
                    g.set_ping_result(res.into());
                }
            });
        });
    });

    // Wake-on-LAN 1-tap PC wake
    let w = ui.as_weak();
    g.on_send_wol(move |mac| {
        let Some(ui) = w.upgrade() else { return };
        let m = mac.trim().to_string();
        remember("wol_mac", m.clone());
        match crate::gestures::send_wol(&m) {
            Ok(()) => {
                ui.global::<GadgetsG>().set_wol_status(format!("Magic packet sent to {m}").into());
                toast(&ui, "Wake-on-LAN packet sent!");
            }
            Err(e) => {
                ui.global::<GadgetsG>().set_wol_status(e.into());
            }
        }
    });

    // Saved Wi-Fi password viewer (current connected Wi-Fi)
    let w = ui.as_weak();
    g.on_show_wifi_pass(move || {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_wifi_pass_info("SSID: Home_5G · Pass: (demo-pass)".into());
            return;
        }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let raw = std::process::Command::new("doas")
                .args(["/usr/libexec/cheip/cheip-helper", "net", "wifi-pass"])
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    if let Some((ssid, psk)) = raw.split_once('|') {
                        let shown = if psk.is_empty() {
                            format!("SSID: {ssid} · Open network")
                        } else {
                            controller::clip_copied(psk);
                            format!("SSID: {ssid} · Password: {psk} (copied)")
                        };
                        ui.global::<GadgetsG>().set_wifi_pass_info(shown.into());
                    } else {
                        ui.global::<GadgetsG>().set_wifi_pass_info("Not connected to Wi-Fi".into());
                    }
                }
            });
        });
    });

    // Quick Linux Terminal launcher (opens built-in Code directly in full-screen Terminal panel!)
    let w = ui.as_weak();
    g.on_open_terminal(move || {
        let Some(ui) = w.upgrade() else { return };
        #[cfg(feature = "native")]
        {
            ui.global::<crate::CodeG>().set_panel(2);
            ui.global::<crate::CodeG>().invoke_opened();
        }
        let sh = ui.global::<Shell>();
        sh.invoke_open_app("code".into(), 180.0, 180.0, 56.0);
    });

    // E-Reader 1-tap preset (Grayscale + Caffeine + Rotate Lock + Vol-key scroll)
    let w = ui.as_weak();
    g.on_toggle_ereader(move || {
        let Some(ui) = w.upgrade() else { return };
        controller::toggle_ereader(&ui);
    });

    // ==================== PORTABLE 4G/LTE WI-FI HOTSPOT ROUTER ====================
    let w = ui.as_weak();
    g.on_toggle_hotspot(move |on, ssid, pass| {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        let ss = ssid.trim().to_string();
        let pw = pass.trim().to_string();
        if on && (ss.is_empty() || pw.len() < 8) {
            ui.global::<GadgetsG>().set_hotspot_on(false);
            ui.global::<GadgetsG>().set_hotspot_status("Password must be at least 8 characters".into());
            return;
        }
        remember("hotspot_ssid", ss.clone());
        ui.global::<GadgetsG>().set_hotspot_on(on);
        if !live {
            ui.global::<GadgetsG>().set_hotspot_status(if on { format!("ON · {ss} (10.42.0.1) demo") } else { "Off".into() }.into());
            return;
        }
        ui.global::<GadgetsG>().set_hotspot_status(if on { "Starting Wi-Fi AP hotspot…" } else { "Stopping hotspot…" }.into());
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let out = if on {
                crate::system::helper_out(&["hotspot", "on", &ss, &pw])
            } else {
                crate::system::helper_out(&["hotspot", "off"])
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let g = ui.global::<GadgetsG>();
                    match out {
                        Some(s) if on && s.trim().starts_with("on|") => {
                            g.set_hotspot_on(true);
                            g.set_hotspot_status(format!("ON · {ss} sharing tablet 4G/internet").into());
                            toast(&ui, &format!("Wi-Fi Hotspot '{ss}' active"));
                        }
                        Some(_) if !on => {
                            g.set_hotspot_on(false);
                            g.set_hotspot_status("Off · Share tablet 4G LTE over Wi-Fi AP".into());
                            toast(&ui, "Wi-Fi Hotspot stopped");
                        }
                        _ => {
                            g.set_hotspot_on(!on);
                            g.set_hotspot_status("Hotspot toggle failed (check wlan0 / dnsmasq)".into());
                            toast(&ui, "Hotspot failed");
                        }
                    }
                }
            });
        });
    });

    // ==================== LAN TCP PORT SCANNER (MINI NMAP) ====================
    let w = ui.as_weak();
    g.on_run_port_scan(move |host| {
        let Some(ui) = w.upgrade() else { return };
        let h = host.trim().to_string();
        if h.split('.').count() != 4 || !h.split('.').all(|o| o.parse::<u8>().is_ok()) {
            ui.global::<GadgetsG>().set_port_result("Enter a valid IPv4 address (e.g. 192.168.1.1)".into());
            return;
        }
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_port_result(parse_port_scan("22|SSH\n80|HTTP\n443|HTTPS\n").into());
            return;
        }
        ui.global::<GadgetsG>().set_port_busy(true);
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let raw = crate::system::helper_out(&["net", "port-scan", &h]).unwrap_or_default();
            let parsed = parse_port_scan(&raw);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let g = ui.global::<GadgetsG>();
                    g.set_port_busy(false);
                    g.set_port_result(parsed.into());
                }
            });
        });
    });

    // ==================== CUSTOM WAYDROID ANDROID LITE STUDIO ====================
    let w = ui.as_weak();
    g.on_and_open(move |pkg| {
        let Some(ui) = w.upgrade() else { return };
        let sh = ui.global::<Shell>();
        let sz = ui.window().size().to_logical(ui.window().scale_factor());
        sh.invoke_open_app(pkg, sz.width / 2.0 - 28.0, sz.height / 2.0, 56.0);
    });

    let w = ui.as_weak();
    g.on_and_gpu_set(move |on| {
        let Some(ui) = w.upgrade() else { return };
        ui.global::<GadgetsG>().set_and_gpu(on);
        ui.global::<GadgetsG>().set_and_msg(if on { "Switching to Adreno 504 Hardware GPU…" } else { "Switching to SwiftShader CPU…" }.into());
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live { return; }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["android", "gpu", if on { "on" } else { "off" }]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let g = ui.global::<GadgetsG>();
                    g.set_and_msg(if ok {
                        if on { "Adreno 504 GPU enabled (gbm/mesa + SkiaGL)" } else { "SwiftShader CPU enabled" }
                    } else { "GPU switch failed" }.into());
                    refresh_stats(&ui);
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_and_ram_set(move |full| {
        let Some(ui) = w.upgrade() else { return };
        ui.global::<GadgetsG>().set_and_full_ram(full);
        ui.global::<GadgetsG>().set_and_msg(if full { "Applying 2 GB Full Heap (384m) profile…" } else { "Applying Go Lite (192m) profile…" }.into());
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live { return; }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["android", "ram-mode", if full { "full" } else { "lite" }]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    ui.global::<GadgetsG>().set_and_msg(if ok {
                        if full { "2 GB Full Heap active (3 apps in RAM)" } else { "Go Lite active (minimum RAM)" }
                    } else { "RAM profile update failed" }.into());
                    refresh_stats(&ui);
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_and_adb_set(move |on| {
        let Some(ui) = w.upgrade() else { return };
        ui.global::<GadgetsG>().set_and_adb(on);
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live { return; }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["android", "adb", if on { "on" } else { "off" }]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    toast(&ui, if ok {
                        if on { "ADB :5555 ON (adb connect 172.16.42.1:5555)" } else { "ADB over network OFF" }
                    } else { "ADB toggle failed" });
                    refresh_stats(&ui);
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_and_dpi_set(move |dpi| {
        let Some(ui) = w.upgrade() else { return };
        ui.global::<GadgetsG>().set_and_dpi(dpi);
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live { return; }
        let ds = dpi.to_string();
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["android", "dpi", &ds]);
            toast_any(if ok { "Android DPI updated live" } else { "Start Android first to apply DPI" });
        });
    });

    let w = ui.as_weak();
    g.on_and_grant_all(move || {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_and_msg("Granted storage, media & camera perms (demo)".into());
            return;
        }
        ui.global::<GadgetsG>().set_and_msg("Granting permissions to all user APKs…".into());
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let out = crate::system::helper_out(&["android", "grant-all"]).unwrap_or_default();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let msg = if out.contains("granted=") {
                        format!("Auto-permissions applied ({})", out.trim())
                    } else {
                        "Start Android first, then tap Grant All Perms".into()
                    };
                    ui.global::<GadgetsG>().set_and_msg(msg.into());
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_and_lite_tune(move || {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_and_msg("Cheip Android Lite tuned (blurs off, bloat disabled)".into());
            return;
        }
        ui.global::<GadgetsG>().set_and_msg("Applying Cheip Android Lite Optimizer…".into());
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let out = crate::system::helper_out(&["android", "lite-tune"]).unwrap_or_default();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let msg = if !out.trim().is_empty() {
                        out.trim().to_string()
                    } else {
                        "Cheip Lite applied (no blurs, SkiaGL, safe debloat, fast UI)".into()
                    };
                    ui.global::<GadgetsG>().set_and_msg(msg.into());
                    refresh_stats(&ui);
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_and_ctl(move |act| {
        let Some(ui) = w.upgrade() else { return };
        let a = act.to_string();
        if a != "restart" && a != "stop" { return; }
        ui.global::<GadgetsG>().set_and_msg(if a == "restart" { "Restarting Waydroid…" } else { "Stopping Waydroid to free RAM…" }.into());
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live { return; }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let ok = if a == "restart" {
                // Stop the old container and its watcher first, then let the
                // compositor helper start the container and its Wayland session.
                let _ = crate::system::helper(&["android", "stop"]);
                #[cfg(feature = "native")]
                {
                    crate::ctl_wl::ensure_android();
                    true
                }
                #[cfg(not(feature = "native"))]
                {
                    crate::system::helper(&["android", "start"])
                }
            } else {
                crate::system::helper(&["android", "stop"])
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    ui.global::<GadgetsG>().set_and_msg(if ok {
                        if a == "restart" { "Waydroid restarted" } else { "Waydroid stopped (RAM reclaimed)" }
                    } else { "Action failed" }.into());
                    refresh_stats(&ui);
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_and_install_apk(move |fname| {
        let Some(ui) = w.upgrade() else { return };
        let name = fname.trim().to_string();
        if name.is_empty() || name.contains('/') || name.contains("..") { return; }
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_and_msg(format!("Installed {name} with auto-permissions (demo)").into());
            return;
        }
        let Some(home) = std::env::var_os("HOME") else { return };
        let full = Path::new(&home).join("Downloads").join(&name);
        let full_s = full.to_string_lossy().to_string();
        ui.global::<GadgetsG>().set_and_busy(true);
        ui.global::<GadgetsG>().set_and_msg(format!("Installing {name} (auto-granting perms)…").into());
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            #[cfg(feature = "native")]
            {
                crate::ctl_wl::ensure_android();
            }
            let ok = crate::system::helper(&["android", "install", &full_s]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let g = ui.global::<GadgetsG>();
                    g.set_and_busy(false);
                    g.set_and_msg(if ok {
                        format!("Installed {name}! Check Home or Full Android UI.")
                    } else {
                        format!("Failed to install {name} (ensure Android is running)")
                    }.into());
                    refresh_stats(&ui);
                }
            });
        });
    });

    // ==================== HARDWARE & 4G LTE MODEM TINKERER LAB ====================
    let w = ui.as_weak();
    g.on_lab_set_gov(move |gov| {
        let Some(ui) = w.upgrade() else { return };
        let gv = gov.to_string();
        ui.global::<GadgetsG>().set_lab_gov(gov);
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live { return; }
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["governor", &gv]);
            toast_any(if ok { "CPU governor applied" } else { "Governor change failed" });
        });
    });

    let w = ui.as_weak();
    g.on_lab_set_band(move |idx| {
        let Some(ui) = w.upgrade() else { return };
        let mode = match idx {
            1 => "4g",
            2 => "3g",
            _ => "auto",
        };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_lab_out(format!("Modem radio preference set to {mode} (demo)").into());
            return;
        }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let out = crate::system::helper_out(&["modem", "band", mode]).unwrap_or_else(|| "Modem not ready".into());
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    ui.global::<GadgetsG>().set_lab_out(out.trim().into());
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_lab_send_at(move |cmd| {
        let Some(ui) = w.upgrade() else { return };
        let c = cmd.trim().to_string();
        if !valid_at_cmd(&c) {
            ui.global::<GadgetsG>().set_lab_out("Invalid AT command (must start with AT)".into());
            return;
        }
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_lab_out(format!("> {c}\n+CSQ: 24,99\nOK").into());
            return;
        }
        ui.global::<GadgetsG>().set_lab_busy(true);
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let out = crate::system::helper_out(&["modem", "at", &c]).unwrap_or_else(|| "No reply from modem AT port".into());
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let g = ui.global::<GadgetsG>();
                    g.set_lab_busy(false);
                    g.set_lab_out(format!("> {c}\n{}", out.trim()).into());
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_lab_ussd(move |code| {
        let Some(ui) = w.upgrade() else { return };
        let c = code.trim().to_string();
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_lab_out(format!("USSD {c}: Balance 50,000 VND (demo)").into());
            return;
        }
        ui.global::<GadgetsG>().set_lab_out(format!("Sending USSD {c}…").into());
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let out = crate::modem::ussd(&c).unwrap_or_else(|error| error);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    ui.global::<GadgetsG>().set_lab_out(out.trim().into());
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_lab_run(move |preset| {
        let Some(ui) = w.upgrade() else { return };
        let p = preset.to_string();
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_lab_out(format!("$ lab {p}\n(demo hardware output)").into());
            return;
        }
        ui.global::<GadgetsG>().set_lab_busy(true);
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let out = crate::system::helper_out(&["lab", "cmd", &p]).unwrap_or_else(|| "No output".into());
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    let g = ui.global::<GadgetsG>();
                    g.set_lab_busy(false);
                    g.set_lab_out(out.trim().into());
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_lab_copy_out(move || {
        let Some(ui) = w.upgrade() else { return };
        let txt = ui.global::<GadgetsG>().get_lab_out().to_string();
        if !txt.is_empty() {
            controller::clip_copied(&txt);
            toast(&ui, "Lab output copied");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_analyzer_parses_bands_and_congestion() {
        let sample = "*:MyHome5G:36:5180 MHz:84:WPA2\n :My\\:Wifi:6:2437 MHz:70:WPA2\n :Other1:6:2437 MHz:50:WPA2\n";
        let (rows, sum) = parse_wifi_scan(sample);
        assert_eq!(rows.len(), 3);
        assert!(rows[0].active);
        assert_eq!(rows[0].band.as_str(), "5G");
        assert_eq!(rows[1].ssid.as_str(), "My:Wifi");
        assert_eq!(rows[1].crowded.as_str(), "2 APs");
        assert!(sum.contains("3 networks"));
    }

    #[test]
    fn lan_host_parser_handles_ip_neigh() {
        let rows = parse_lan_hosts("192.168.1.1|aa:bb:cc:dd:ee:ff|REACHABLE\n");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].mac.as_str(), "AA:BB:CC:DD:EE:FF");
    }

    #[test]
    fn hid_macro_mappings_valid() {
        assert_eq!(hid_macro_code("copy"), Some((0x01, 0x06)));
        assert_eq!(hid_macro_code("lock"), Some((0x08, 0x0f)));
        assert_eq!(hid_macro_code("unknown"), None);
    }

    #[test]
    fn android_status_and_port_scan_parsers() {
        let st = parse_android_status("RUNNING|gpu|full|on|180|192.168.240.112|4").unwrap();
        assert_eq!(st.0, "Running");
        assert!(st.1);
        assert!(st.2);
        assert!(st.3);
        assert_eq!(st.4, 180);
        assert_eq!(st.5, "192.168.240.112");
        assert_eq!(st.6, "4");
        let ps = parse_port_scan("22|SSH\n8080|HTTP-Proxy\n");
        assert!(ps.contains("22/SSH") && ps.contains("8080/HTTP-Proxy"));
        assert!(valid_at_cmd("AT+CSQ"));
        assert!(valid_at_cmd("ATI"));
        assert!(!valid_at_cmd("rm -rf /"));
    }
}
