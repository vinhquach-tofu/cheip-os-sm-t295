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

#[cfg(all(feature = "native", unix))]
fn write_hid_kbd(modifier: u8, key: u8) -> bool {
    use std::io::Write;
    let Some(mut f) = open_hid_nonblock("/dev/hidg0") else {
        return false;
    };
    let press = [modifier, 0, key, 0, 0, 0, 0, 0];
    let release = [0u8; 8];
    if f.write_all(&press).is_err() {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(20));
    let _ = f.write_all(&release);
    true
}

#[cfg(not(all(feature = "native", unix)))]
fn write_hid_kbd(_modifier: u8, _key: u8) -> bool {
    false
}

#[cfg(all(feature = "native", unix))]
fn write_hid_mouse(buttons: u8, dx: i8, dy: i8, wheel: i8) -> bool {
    use std::io::Write;
    let Some(mut f) = open_hid_nonblock("/dev/hidg1") else {
        return false;
    };
    let rep = [buttons, dx as u8, dy as u8, wheel as u8];
    f.write_all(&rep).is_ok()
}

#[cfg(not(all(feature = "native", unix)))]
fn write_hid_mouse(_buttons: u8, _dx: i8, _dy: i8, _wheel: i8) -> bool {
    false
}

/// Coalesced single-worker touchpad delta transmitter (prevents spawning 60 threads/sec
/// or out-of-order HID packets during fast finger movement).
fn queue_hid_mouse_move(dx: i32, dy: i32) {
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    static ACC_X: AtomicI32 = AtomicI32::new(0);
    static ACC_Y: AtomicI32 = AtomicI32::new(0);
    static BUSY: AtomicBool = AtomicBool::new(false);
    ACC_X.fetch_add(dx, Ordering::Relaxed);
    ACC_Y.fetch_add(dy, Ordering::Relaxed);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::bg(|| loop {
        let rx = ACC_X.swap(0, Ordering::Relaxed);
        let ry = ACC_Y.swap(0, Ordering::Relaxed);
        if rx == 0 && ry == 0 {
            BUSY.store(false, Ordering::SeqCst);
            if (ACC_X.load(Ordering::Relaxed) != 0 || ACC_Y.load(Ordering::Relaxed) != 0)
                && !BUSY.swap(true, Ordering::SeqCst)
            {
                continue;
            }
            return;
        }
        let mut rem_x = rx;
        let mut rem_y = ry;
        while rem_x != 0 || rem_y != 0 {
            let sx = rem_x.clamp(-120, 120) as i8;
            let sy = rem_y.clamp(-120, 120) as i8;
            rem_x -= sx as i32;
            rem_y -= sy as i32;
            if !write_hid_mouse(0, sx, sy, 0) {
                break;
            }
        }
    });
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

fn mirror_url_from_ip(wip: &str) -> String {
    if !wip.is_empty() {
        format!("USB: http://172.16.42.1:8081/mirror  ·  Wi-Fi: http://{wip}:8081/mirror")
    } else {
        "USB: http://172.16.42.1:8081/mirror  ·  PC Hub: :8081/pc".into()
    }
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
        let pc_disp_alive = if tab == 1 {
            std::fs::read_to_string("/run/cheip-pc-display.pid")
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .map(|pid| Path::new(&format!("/proc/{pid}")).exists())
                .unwrap_or(false)
        } else {
            false
        };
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
            if tab == 1 {
                g.set_pc_display_on(pc_disp_alive);
                g.set_pc_display_status(if pc_disp_alive {
                    "Listening on UDP :5600 (Venus HW H.264 · waiting for PC stream)".into()
                } else {
                    "Off · Tap Start Receiver, then run Windows/Linux installer on PC".into()
                });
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
        if let Some(url) = s.store.data.prefs.get("monitor_url") {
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
        let mr_alive = std::fs::read_to_string("/run/cheip-mirror.pid")
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(|pid| Path::new(&format!("/proc/{pid}")).exists())
            .unwrap_or(false);
        if mr_alive {
            sysg.set_mirror_on(true);
            sysg.set_mirror_url(mirror_url_from_ip(&local_wifi_ip()).into());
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
        std::thread::spawn(move || {
            if !write_hid_kbd(m, k) {
                toast_any("Enable USB HID mode & connect USB cable to PC");
            }
        });
    });

    // USB Touchpad move / click / scroll (non-blocking coalesced single worker)
    g.on_hid_mouse_move(|dx, dy| {
        queue_hid_mouse_move(dx, dy);
    });
    g.on_hid_mouse_click(|btn| {
        let b = (btn as u8) & 0x07;
        crate::bg(move || {
            if write_hid_mouse(b, 0, 0, 0) {
                std::thread::sleep(std::time::Duration::from_millis(25));
                let _ = write_hid_mouse(0, 0, 0, 0);
            }
        });
    });
    g.on_hid_mouse_scroll(|delta| {
        let s = delta.clamp(-10, 10) as i8;
        crate::bg(move || {
            let _ = write_hid_mouse(0, 0, 0, s);
        });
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

    // PC -> Tab 60 FPS Display Receiver (Venus H.264 GStreamer / Moonlight)
    let w = ui.as_weak();
    g.on_launch_pc_display(move || {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        if !live {
            ui.global::<GadgetsG>().set_pc_display_on(true);
            ui.global::<GadgetsG>().set_pc_display_status("Listening on UDP :5600 (demo)".into());
            toast(&ui, "60 FPS PC Display Receiver ready (UDP :5600)");
            return;
        }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let ok = crate::system::helper(&["pc-display", "start"]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    ui.global::<GadgetsG>().set_pc_display_on(ok);
                    toast(&ui, if ok {
                        "60 FPS Display Receiver ON (UDP :5600) — run installer on PC"
                    } else {
                        "Install gstreamer-tools or moonlight-qt for native receiver"
                    });
                    refresh_stats(&ui);
                }
            });
        });
    });

    let w = ui.as_weak();
    g.on_stop_pc_display(move || {
        let Some(ui) = w.upgrade() else { return };
        let live = shared().map(|s| s.borrow().live).unwrap_or(false);
        ui.global::<GadgetsG>().set_pc_display_on(false);
        if !live {
            ui.global::<GadgetsG>().set_pc_display_status("Off".into());
            return;
        }
        let w2 = ui.as_weak();
        std::thread::spawn(move || {
            let _ = crate::system::helper(&["pc-display", "stop"]);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w2.upgrade() {
                    toast(&ui, "60 FPS Display Receiver stopped");
                    refresh_stats(&ui);
                }
            });
        });
    });

    // 1-Tap PC Installer Hub starter: turns on gtolte-mirror (:8081/pc) and copies link
    let w = ui.as_weak();
    g.on_start_pc_hub(move || {
        let Some(ui) = w.upgrade() else { return };
        if !ui.global::<Sys>().get_mirror_on() {
            ui.global::<GadgetsG>().invoke_toggle_mirror(true);
        }
        controller::clip_copied("http://172.16.42.1:8081/pc");
        toast(&ui, "PC Hub ON · Open http://172.16.42.1:8081/pc on PC (copied)");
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
            let ok = crate::system::helper(&["android", &a]);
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
