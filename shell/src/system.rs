//! Lettura e controllo dell'hardware via sysfs/procfs. Tutto best effort:
//! sul PC di sviluppo i file mancano e si torna ai valori di riserva.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn read_trim(p: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string())
}

fn class_dirs(class: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(format!("/sys/class/{class}"))
        .map(|it| it.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Mount point of the microSD card, if one is mounted (mmcblk1*)
pub fn sd_mount() -> Option<PathBuf> {
    let s = fs::read_to_string("/proc/mounts").ok()?;
    for l in s.lines() {
        let mut it = l.split_whitespace();
        let dev = it.next().unwrap_or("");
        let mp = it.next().unwrap_or("");
        if dev.starts_with("/dev/mmcblk1") && !mp.is_empty() {
            let p = PathBuf::from(mp.replace("\\040", " "));
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    None
}

/// True when the kernel exposes a real hardware fuel gauge (`capacity` sysfs)
/// such as pmi632-battery on SM-T295 (no voltage-curve rate-limiting needed).
pub fn has_hw_fuel_gauge() -> bool {
    class_dirs("power_supply").into_iter().any(|d| {
        read_trim(d.join("type")).as_deref() == Some("Battery")
            && read_trim(d.join("capacity")).and_then(|c| c.parse::<i32>().ok()).is_some()
    })
}

/// (percentuale, in carica)
pub fn battery() -> Option<(i32, bool)> {
    for d in class_dirs("power_supply") {
        if read_trim(d.join("type")).as_deref() == Some("Battery") {
            // smbb-bif on the Lumia is a Battery without capacity: fall through
            if let Some(cap) = read_trim(d.join("capacity")).and_then(|c| c.parse::<i32>().ok()) {
                let st = read_trim(d.join("status"));
                let charging = match st.as_deref() {
                    Some("Charging") => true,
                    Some("Full") => charger_online().unwrap_or(true),
                    _ => false,
                };
                let cap = if st.as_deref() == Some("Full") && cap >= 98 { 100 } else { cap.clamp(0, 100) };
                return Some((cap, charging));
            }
        }
    }
    // No fuel gauge (Lumia: pm8226 has no BMS driver): estimate from the
    // battery voltage read by the PMIC ADC, with Nokia's own table
    let plugged = class_dirs("power_supply").iter().any(|d| {
        read_trim(d.join("status")).as_deref() == Some("Charging")
            || (read_trim(d.join("online")).as_deref() == Some("1") && read_trim(d.join("type")).as_deref() != Some("Battery"))
    });
    // Really charging (current going into the battery), not only plugged in
    let charging = class_dirs("power_supply").iter().any(|d| read_trim(d.join("status")).as_deref() == Some("Charging"));
    // No voltage reading: the charging state is still real (level -1 = unknown)
    let Some(mv) = vbat_mv() else {
        let has_charger = class_dirs("power_supply").iter().any(|d| d.join("status").exists() || d.join("online").exists());
        return has_charger.then_some((-1, plugged));
    };
    // While current flows into the battery its terminals read higher than the
    // resting voltage: about 1 A through ~0.1 ohm (Nokia RBAT at 23 C)
    // On battery the terminals sag under load (screen, processor): about
    // 0.14 ohm inside the cell. Without a current sensor (no BMS driver on
    // pm8226) the load is estimated, and the best reading of the last two
    // minutes counts: a busy moment must not show as 20% gone for good
    // (0.5.9: the level fell fast with the screen on and never came back)
    let ocv = if charging { mv - 90 } else { rested_mv(mv + (est_load_ma() * 0.14) as i32) };
    // Constant voltage phase: the terminals sit at 4.30 V, so the voltage says
    // ~90% for the whole last part of the charge (the old cap at 90%). Time in
    // that phase counts instead: 90% on entering, 100% after ~30 minutes
    let target = soc_from_ocv(ocv).max(cv_floor(plugged, mv));
    // Real fuel gauge when the PMIC current sensor answers: count the charge
    // going in and out, anchored to Nokia's voltage table when it is reliable
    if let Some(pct) = gauge_update(mv, target, plugged, charging) {
        return Some((pct, plugged));
    }
    Some((smooth_soc(target, charging, plugged), plugged))
}

/// Estimated battery current in mA: screen off ~60 mA, on ~230 mA plus the
/// processor's share
fn est_load_ma() -> f64 {
    if Path::new("/run/cheip-screen-off").exists() {
        return 60.0;
    }
    230.0 + 420.0 * cpu_busy()
}

/// Share of the processor in use since the last call (0..1)
fn cpu_busy() -> f64 {
    use std::sync::Mutex;
    static LAST: Mutex<Option<(u64, u64)>> = Mutex::new(None);
    let Some(line) = fs::read_to_string("/proc/stat").ok().and_then(|t| t.lines().next().map(String::from)) else { return 0.3 };
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 5 {
        return 0.3;
    }
    let idle = v[3] + v[4];
    let total: u64 = v.iter().sum();
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let r = match *g {
        Some((pi, pt)) if total > pt => 1.0 - (idle.saturating_sub(pi)) as f64 / (total - pt) as f64,
        _ => 0.3,
    };
    *g = Some((idle, total));
    r.clamp(0.0, 1.0)
}

/// The highest compensated reading of the last two minutes
fn rested_mv(mv: i32) -> i32 {
    use std::sync::Mutex;
    static WIN: Mutex<Vec<(web_time::Instant, i32)>> = Mutex::new(Vec::new());
    let now = web_time::Instant::now();
    let mut w = WIN.lock().unwrap_or_else(|e| e.into_inner());
    w.retain(|(t, _)| now.duration_since(*t).as_secs() < 120);
    w.push((now, mv));
    w.iter().map(|(_, v)| *v).max().unwrap_or(mv)
}

fn cv_floor(plugged: bool, mv: i32) -> i32 {
    use std::sync::Mutex;
    static SINCE: Mutex<Option<web_time::Instant>> = Mutex::new(None);
    let mut g = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    if !plugged || mv < 4240 {
        // A short dip (the charge script restarting the charger) keeps the time
        if !plugged || mv < 4150 {
            *g = None;
        }
        return 0;
    }
    let since = *g.get_or_insert_with(web_time::Instant::now);
    (90 + (since.elapsed().as_secs() / 180) as i32).min(100)
}

/// BV-T5A nominal capacity (Lumia 735)
const BATTERY_MAH: f64 = 2220.0;

struct Gauge {
    mah: f64,
    last: web_time::Instant,
    saved: web_time::Instant,
    quiet_since: Option<web_time::Instant>,
    /// IADC channel that measures the battery (0 internal, 1 external sense)
    channel: Option<u8>,
    /// +1 if a positive reading means discharge, -1 if charge, 0 not known yet
    sign: f64,
    last_ma: f64,
}

static GAUGE: std::sync::Mutex<Option<Gauge>> = std::sync::Mutex::new(None);

fn gauge_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/cheip-gauge"))
}

/// Battery current from the PMIC IADC, in mA, for one channel
fn iadc_ma(ch: u8) -> Option<f64> {
    for d in fs::read_dir("/sys/bus/iio/devices").ok()?.flatten() {
        if read_trim(d.path().join("name")).map(|n| n.contains("iadc") || n.contains("adc@3600")).unwrap_or(false) {
            let ua: f64 = read_trim(d.path().join(format!("in_current{ch}_raw")))?.parse().ok()?;
            return Some(ua / 1000.0);
        }
    }
    None
}

/// Last measured battery current in mA (positive = draining), for the Log
pub fn battery_current_ma() -> Option<f64> {
    let g = GAUGE.lock().ok()?;
    g.as_ref().filter(|g| g.sign != 0.0).map(|g| g.last_ma)
}

fn gauge_update(mv: i32, ocv_pct: i32, plugged: bool, _charging: bool) -> Option<i32> {
    let mut lock = GAUGE.lock().unwrap_or_else(|e| e.into_inner());
    let now = web_time::Instant::now();
    if lock.is_none() {
        // Resume from the saved state if it still agrees with the voltage,
        // otherwise start from the voltage table
        let ocv_mah = ocv_pct as f64 / 100.0 * BATTERY_MAH;
        let saved: Option<(f64, u8, f64)> = gauge_file().and_then(|f| fs::read_to_string(f).ok()).and_then(|t| {
            let v: Vec<&str> = t.split_whitespace().collect();
            Some((v.first()?.parse().ok()?, v.get(1)?.parse().ok()?, v.get(2)?.parse().ok()?))
        });
        let (mah, channel, sign) = match saved {
            Some((m, c, sg)) if (m - ocv_mah).abs() < BATTERY_MAH * 0.15 => (m, Some(c), sg),
            Some((_, c, sg)) => (ocv_mah, Some(c), sg),
            None => (ocv_mah, None, 0.0),
        };
        *lock = Some(Gauge { mah, last: now, saved: now, quiet_since: None, channel, sign, last_ma: 0.0 });
    }
    let g = lock.as_mut()?;
    // Pick the sense channel: on battery alone the phone draws 30 mA..3 A
    let channel = match g.channel {
        Some(c) => c,
        None => {
            if plugged {
                return None;
            }
            let c = [1u8, 0].into_iter().find(|&c| iadc_ma(c).map(|i| (30.0..3000.0).contains(&i.abs())).unwrap_or(false))?;
            g.channel = Some(c);
            c
        }
    };
    let i = iadc_ma(channel)?;
    if g.sign == 0.0 {
        // Unplugged, the battery can only discharge: that tells the sign
        if plugged || i.abs() < 30.0 {
            return None;
        }
        g.sign = if i > 0.0 { 1.0 } else { -1.0 };
    }
    let drain = g.sign * i;
    g.last_ma = drain;
    let dt_h = now.duration_since(g.last).as_secs_f64() / 3600.0;
    g.last = now;
    if dt_h < 0.1 {
        g.mah -= drain * dt_h;
    }
    // Long rest on battery: the voltage is the resting voltage, pull toward it
    if !plugged && drain.abs() < 40.0 {
        let since = *g.quiet_since.get_or_insert(now);
        if now.duration_since(since).as_secs() > 15 * 60 {
            g.mah = 0.7 * g.mah + 0.3 * (ocv_pct as f64 / 100.0 * BATTERY_MAH);
            g.quiet_since = Some(now);
        }
    } else {
        g.quiet_since = None;
    }
    // Constant voltage phase (the charger holds 4.30 V): the level follows
    // the charge current as it tapers. Counting alone stopped near 90%
    // (an aged cell holds less than 2220 mAh), and the charge script restarts
    // the charger after it ends, so "not charging" never lasted
    if plugged && mv >= 4240 {
        let ich = (-drain).max(0.0);
        let floor = if ich < 120.0 { 1.0 } else { (0.99 - (ich - 120.0) / 880.0 * 0.14).max(0.85) };
        g.mah = g.mah.max(floor * BATTERY_MAH).max(ocv_pct as f64 / 100.0 * BATTERY_MAH);
    }
    // Nearly empty under load: never show more than the voltage allows
    if !plugged && mv < 3500 {
        g.mah = g.mah.min(0.03 * BATTERY_MAH);
    }
    g.mah = g.mah.clamp(0.0, BATTERY_MAH);
    if now.duration_since(g.saved).as_secs() > 60 {
        g.saved = now;
        if let Some(f) = gauge_file() {
            let _ = fs::create_dir_all(f.parent().unwrap());
            let _ = fs::write(f, format!("{:.1} {} {}\n", g.mah, channel, g.sign));
        }
    }
    Some((g.mah / BATTERY_MAH * 100.0).round() as i32)
}

/// Is a charger cable connected? Cheap sysfs read, for the fast cable watcher
pub fn charger_online() -> Option<bool> {
    let dirs = class_dirs("power_supply");
    let mut seen = false;
    for d in &dirs {
        if read_trim(d.join("type")).as_deref() == Some("Battery") {
            continue;
        }
        if let Some(v) = read_trim(d.join("online")) {
            seen = true;
            if v == "1" {
                return Some(true);
            }
        }
    }
    seen.then_some(false)
}

/// Nokia BV-T5A profile (BATTERY.PROVISION on the Lumia 735, OCV vs SOC at
/// 23 C): resting voltage in mV for each charge level
pub fn soc_from_ocv(mv: i32) -> i32 {
    const T: [(i32, i32); 30] = [
        (3100, 0), (3408, 1), (3519, 2), (3589, 3), (3644, 4), (3675, 5), (3682, 6), (3685, 7), (3686, 8), (3687, 9),
        (3688, 10), (3715, 15), (3745, 20), (3763, 25), (3773, 30), (3782, 35), (3794, 40), (3810, 45), (3831, 50), (3872, 55),
        (3917, 60), (3953, 65), (3977, 70), (4040, 75), (4083, 80), (4137, 85), (4191, 90), (4249, 95), (4317, 100), (9999, 100),
    ];
    if mv <= T[0].0 {
        return 0;
    }
    for w in T.windows(2) {
        let ((v0, p0), (v1, p1)) = (w[0], w[1]);
        if mv <= v1 {
            return (p0 + (p1 - p0) * (mv - v0) / (v1 - v0).max(1)).clamp(0, 100);
        }
    }
    100
}

/// The shown level never jumps: one point at a time toward the measured one,
/// never up while discharging and never down while charging
fn smooth_soc(target: i32, charging: bool, plugged: bool) -> i32 {
    use std::sync::Mutex;
    static LAST: Mutex<Option<(i32, web_time::Instant)>> = Mutex::new(None);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = web_time::Instant::now();
    let Some((shown, t)) = *g else {
        *g = Some((target, now));
        return target;
    };
    if now.duration_since(t).as_secs() < 20 || target == shown {
        return shown;
    }
    let next = if target > shown && (charging || plugged) {
        shown + 1
    } else if target < shown && !charging {
        shown - 1
    } else {
        shown
    };
    *g = Some((next, now));
    next
}

/// Battery voltage in mV from the PMIC ADC: vbat if present, else VPH_PWR
/// (channel 7 on pm8226, the system rail fed straight by the battery)
pub fn vbat_mv() -> Option<i32> {
    for d in fs::read_dir("/sys/bus/iio/devices").ok()?.flatten() {
        let vadc = read_trim(d.path().join("name")).map(|n| n.contains("vadc") || n.contains("adc@3100")).unwrap_or(false);
        // pm8226 VADC: channel 6 is VBAT_SNS, the battery itself (channel 7,
        // VPH_PWR, is the system rail: on the charger it reads the charger's
        // ~4.3 V and the level showed 98% on an almost empty battery). The
        // driver gives no scaled value for channel 6, so convert its raw count
        // with the two reference channels: 14 = ground, 10 = 1.25 V; prescale 1/3
        if vadc {
            let rd = |n: &str| read_trim(d.path().join(n)).and_then(|v| v.parse::<i64>().ok());
            if let (Some(r6), Some(r14), Some(r10)) = (rd("in_voltage6_raw"), rd("in_voltage14_raw"), rd("in_voltage10_raw")) {
                let ref_uv = rd("in_voltage10_input").filter(|v| (1_200_000..1_300_000).contains(v)).unwrap_or(1_250_000);
                if r10 > r14 && r6 > r14 {
                    let mv = ((r6 - r14) * ref_uv / (r10 - r14) * 3 / 1000) as i32;
                    if (2500..4600).contains(&mv) {
                        return Some(mv);
                    }
                }
            }
        }
        // Channels with a label file (spmi-vadc). The battery's own sense line
        // (vbat_sns, added by Cheip OS to the device tree) first: vph_pwr is the
        // system rail and on the charger it shows the charger, not the battery.
        for want in ["vbat", "vph"] {
            for f in fs::read_dir(d.path()).ok()?.flatten() {
                let n = f.file_name().to_string_lossy().to_string();
                if let Some(ch) = n.strip_suffix("_label") {
                    let label = read_trim(f.path()).unwrap_or_default();
                    if label.contains(want) {
                        if let Some(raw) = read_trim(d.path().join(format!("{ch}_input"))).and_then(|v| v.parse::<i64>().ok()) {
                            let mv = if raw > 100_000 { raw / 1000 } else { raw };
                            if (2500..5000).contains(&mv) { return Some(mv as i32); }
                        }
                    }
                }
            }
        }
        for f in fs::read_dir(d.path()).ok()?.flatten() {
            let n = f.file_name().to_string_lossy().to_string();
            let hit = (n.contains("vbat") || n.contains("vph") || (vadc && n == "in_voltage7_input")) && n.ends_with("_input");
            if hit {
                let raw: i64 = read_trim(f.path())?.parse().ok()?;
                // spmi-vadc reports microvolts
                let mv = if raw > 100_000 { raw / 1000 } else { raw };
                if (2500..5000).contains(&mv) { return Some(mv as i32); }
            }
        }
    }
    None
}


/// Battery numbers for Settings > Battery. Charge, current, voltage and
/// temperature come from the kernel fuel gauge when it answers; health and
/// cycles from the battery driver when it has them, otherwise cycles are
/// counted by Cheip OS itself
#[derive(Clone, Default, Debug)]
pub struct PowerInfo {
    /// charge left in mAh (gauge), None without a current sensor
    pub mah: Option<f64>,
    /// average current in mA over the last minutes, positive = draining
    pub ma: Option<f64>,
    pub capacity_mah: f64,
    /// true when the battery has a kernel fuel gauge (`capacity` sysfs)
    pub hw_gauge: bool,
    /// measured wear against the design capacity, when the learned full
    /// capacity is real (not the design copy) or the gauge reports cycles
    pub health: Option<i32>,
    /// kernel health state text (JEITA): Good, Warm, Cool, Cold, Overheat
    pub health_text: Option<String>,
    pub cycles: Option<f64>,
    /// true: counted by Cheip OS (the battery does not report them)
    pub cycles_counted: bool,
    /// kernel `status` text: Charging, Discharging, Full, Not charging
    pub status: Option<String>,
    /// kernel `charge_type` text: Fast, Standard, Trickle, ...
    pub charge_type: Option<String>,
    pub technology: Option<String>,
    pub present: Option<bool>,
    /// instantaneous battery current in mA, Cheip sign: negative = charging
    pub current_now: Option<f64>,
    /// battery terminal voltage in mV
    pub voltage_now: Option<i32>,
    /// open-circuit (rested) voltage in mV when the gauge computes it
    pub voltage_ocv: Option<i32>,
    /// battery temperature in tenths of a degree Celsius (285 = 28.5 °C)
    pub temp: Option<i32>,
    /// charge now / learned full / design capacity in mAh
    pub charge_now: Option<f64>,
    pub charge_full: Option<f64>,
    pub charge_full_design: Option<f64>,
    pub cycle_count: Option<i32>,
    /// seconds the kernel estimates to full / empty, when it reports them
    pub time_to_full_now: Option<i64>,
    pub time_to_empty_now: Option<i64>,
}

impl PowerInfo {
    pub fn status_summary(&self) -> String {
        match self.status.as_deref() {
            Some("Charging") => crate::i18n::tr("Charging"),
            Some("Discharging") => crate::i18n::tr("Discharging"),
            Some("Full") => crate::i18n::tr("Full"),
            Some("Not charging") => crate::i18n::tr("Not charging"),
            Some(other) if !other.is_empty() => other.to_string(),
            _ => crate::i18n::tr("Not reported"),
        }
    }

    /// Health as Settings shows it: measured wear when the gauge learned a
    /// full capacity different from the design one, plus the kernel's health
    /// state (JEITA Good/Warm/Cool/Cold/Overheat). Never invents a percentage
    /// from a driver that just copies the design capacity.
    pub fn health_summary(&self) -> String {
        let state = self.health_text.as_deref();
        match (self.health, state) {
            (Some(h), Some(s)) => crate::i18n::tr("%1% of design capacity · %2").replace("%1", &h.to_string()).replace("%2", s),
            (Some(h), None) => crate::i18n::tr("%1% of design capacity").replace("%1", &h.to_string()),
            (None, Some(s)) if self.hw_gauge && self.charge_full_design.is_some() => {
                let design = self.charge_full_design.unwrap_or(self.capacity_mah);
                crate::i18n::tr("%1 · capacity not learned yet (design %2 mAh)").replace("%1", s).replace("%2", &format!("{design:.0}"))
            }
            (None, Some(s)) => crate::i18n::tr("%1 · wear not reported by kernel").replace("%1", s),
            (None, None) if self.hw_gauge => crate::i18n::tr("Not learned by the fuel gauge yet"),
            (None, None) if !self.hw_gauge && self.mah.is_some() && self.capacity_mah > 0.0 => crate::i18n::tr("Not measured by kernel (design %1 mAh)").replace("%1", &format!("{:.0}", self.capacity_mah)),
            (None, None) => crate::i18n::tr("Not reported by this battery"),
        }
    }

    pub fn cycles_summary(&self) -> String {
        if let Some(c) = self.cycle_count {
            return crate::i18n::tr("%1 charge cycles").replace("%1", &c.to_string());
        }
        match self.cycles {
            Some(c) if self.cycles_counted => crate::i18n::tr("%1 since Cheip OS was installed").replace("%1", &format!("{c:.1}")),
            Some(c) => format!("{c:.0}"),
            None => crate::i18n::tr("Not reported by fuel gauge"),
        }
    }

    pub fn voltage_now_summary(&self) -> String {
        match self.voltage_now {
            Some(v) if v > 0 => format!("{:.3} V", v as f64 / 1000.0),
            _ => String::new(),
        }
    }

    pub fn voltage_ocv_summary(&self) -> String {
        match self.voltage_ocv {
            Some(v) if v > 0 => format!("{:.3} V", v as f64 / 1000.0),
            _ => String::new(),
        }
    }

    pub fn current_now_summary(&self) -> String {
        match self.current_now {
            Some(ma) if ma < -5.0 => crate::i18n::tr("Charging at %1 mA").replace("%1", &format!("{:.0}", -ma)),
            Some(ma) if ma > 5.0 => crate::i18n::tr("Using %1 mA").replace("%1", &format!("{ma:.0}")),
            Some(_) => crate::i18n::tr("No current flowing"),
            None => String::new(),
        }
    }

    pub fn temp_summary(&self) -> String {
        match self.temp {
            Some(t) if (-500..1500).contains(&t) => format!("{:.1} °C", t as f64 / 10.0),
            _ => String::new(),
        }
    }

    pub fn charge_now_summary(&self) -> String {
        match (self.charge_now, self.charge_full.or(self.charge_full_design)) {
            (Some(n), Some(f)) if f > 0.0 => crate::i18n::tr("%1 of %2 mAh").replace("%1", &format!("{n:.0}")).replace("%2", &format!("{f:.0}")),
            (Some(n), _) => format!("{n:.0} mAh"),
            _ => String::new(),
        }
    }

    pub fn charge_full_summary(&self) -> String {
        self.charge_full.map(|v| format!("{v:.0} mAh")).unwrap_or_default()
    }

    pub fn design_summary(&self) -> String {
        self.charge_full_design.map(|v| format!("{v:.0} mAh")).unwrap_or_default()
    }

    pub fn charge_type_summary(&self) -> String {
        match self.charge_type.as_deref() {
            Some("Fast") => crate::i18n::tr("Fast charging"),
            Some("Standard") => crate::i18n::tr("Standard"),
            Some("Trickle") => crate::i18n::tr("Trickle"),
            Some("Adaptive") => crate::i18n::tr("Adaptive"),
            Some(s) => s.to_string(),
            None => String::new(),
        }
    }

    pub fn technology_summary(&self) -> String {
        match self.technology.as_deref() {
            Some("Li-ion") => crate::i18n::tr("Lithium-ion"),
            Some("Li-poly") => crate::i18n::tr("Lithium-polymer"),
            Some("LiFe") => crate::i18n::tr("Lithium iron phosphate"),
            Some("NiMH") => crate::i18n::tr("Nickel-metal hydride"),
            Some("NiCd") => crate::i18n::tr("Nickel-cadmium"),
            Some(s) => s.to_string(),
            None => String::new(),
        }
    }
}

static POWER_EMA: std::sync::Mutex<Option<(f64, web_time::Instant, f64)>> = std::sync::Mutex::new(None);

fn cycles_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/cheip-cycles"))
}

pub fn power_info() -> PowerInfo {
    let mut info = PowerInfo { capacity_mah: BATTERY_MAH, ..Default::default() };
    // Prefer the battery node that actually has a fuel gauge (capacity sysfs).
    let mut batt_dir: Option<PathBuf> = None;
    for d in class_dirs("power_supply") {
        if read_trim(d.join("type")).as_deref() != Some("Battery") {
            continue;
        }
        let has_cap = read_trim(d.join("capacity")).and_then(|c| c.parse::<i32>().ok()).is_some();
        if has_cap {
            info.hw_gauge = true;
            batt_dir = Some(d);
            break;
        }
        if batt_dir.is_none() {
            batt_dir = Some(d);
        }
    }
    // Legacy Cheip estimator (Lumia without a BMS driver): integrate current
    // and count cycles since install. Hardware fuel gauges keep their own SOC.
    if !info.hw_gauge {
        let (mah, raw) = {
            let g = GAUGE.lock().ok();
            let g = g.as_ref().and_then(|g| g.as_ref());
            (g.map(|g| g.mah), g.filter(|g| g.sign != 0.0).map(|g| g.last_ma))
        };
        info.mah = mah;
        if let Some(ma) = raw {
            let mut e = POWER_EMA.lock().unwrap_or_else(|e| e.into_inner());
            let now = web_time::Instant::now();
            let (avg, drained) = match *e {
                Some((avg, t, drained)) => {
                    let dt = now.duration_since(t).as_secs_f64().min(60.0);
                    // about a 3 minute average: phone calls and app starts do
                    // not make the estimate jump
                    let a = (dt / 180.0).min(1.0);
                    (avg + (ma - avg) * a, drained + ma.max(0.0) * dt / 3600.0)
                }
                None => {
                    let d = cycles_file().and_then(|p| fs::read_to_string(p).ok()).and_then(|t| t.trim().parse().ok()).unwrap_or(0.0);
                    (ma, d)
                }
            };
            // the drained total is saved every ~20 mAh
            if let Some((_, _, old)) = *e {
                if (drained / 20.0).floor() != (old / 20.0).floor() {
                    if let Some(p) = cycles_file() {
                        let _ = fs::write(p, format!("{drained:.1}"));
                    }
                }
            }
            *e = Some((avg, now, drained));
            info.ma = Some(avg);
            info.cycles = Some(drained / BATTERY_MAH);
            info.cycles_counted = true;
        }
    }
    let Some(d) = batt_dir else { return info };
    let num = |f: &str| read_trim(d.join(f)).and_then(|v| v.parse::<f64>().ok());
    let int = |f: &str| read_trim(d.join(f)).and_then(|v| v.parse::<i64>().ok());
    let text = |f: &str| read_trim(d.join(f)).filter(|s| !s.is_empty());
    info.status = text("status");
    info.charge_type = text("charge_type").filter(|s| s.as_str() != "Unknown");
    info.health_text = text("health").filter(|s| s.as_str() != "Unknown");
    info.technology = text("technology").filter(|s| s.as_str() != "Unknown");
    info.present = text("present").map(|s| s == "1");

    // energy_* is in µWh and cannot be displayed as charge.
    let mah = |v: f64| v / 1000.0;
    let full = num("charge_full").filter(|v| *v > 0.0).map(mah);
    let design = num("charge_full_design").filter(|v| *v > 0.0).map(mah);
    info.charge_full = full;
    info.charge_full_design = design;
    info.charge_now = num("charge_now").filter(|v| *v >= 0.0).map(mah);
    if let Some(f) = full.or(design).filter(|v| *v > 100.0) {
        info.capacity_mah = f;
    }
    // Voltage is in µV (a few drivers give mV already).
    let mv = |v: f64| if v > 100_000.0 { (v / 1000.0).round() as i32 } else { v.round() as i32 };
    info.voltage_now = num("voltage_now").map(mv);
    info.voltage_ocv = num("voltage_ocv").map(mv);
    info.temp = num("temp").map(|v| v.round() as i32);
    info.time_to_full_now = int("time_to_full_now").filter(|v| *v > 0);
    info.time_to_empty_now = int("time_to_empty_now").filter(|v| *v > 0);
    // Preserve the measured current even during charge inhibition.
    info.current_now = num("current_now").map(|ua| -ua / 1000.0);
    if info.mah.is_none() {
        info.mah = info.charge_now;
    }
    if info.ma.is_none() {
        info.ma = info.current_now;
    }
    let hw_cycles = int("cycle_count").filter(|c| (0..=i32::MAX as i64).contains(c));
    // Wear is only real when the gauge learned a full capacity different from
    // design (mainline drivers copying design into charge_full report no wear)
    // A cycle count alone is not a measurement of wear.
    if let (Some(f), Some(ds)) = (full, design) {
        if ds > 0.0 && ((f - ds).abs() > 20.0) {
            info.health = Some(((f / ds) * 100.0).round().clamp(1.0, 100.0) as i32);
        }
    }
    if let Some(c) = hw_cycles {
        info.cycle_count = Some(c as i32);
        info.cycles = Some(c as f64);
        info.cycles_counted = false;
    }
    info
}

// ---------- Device Info (DevCheck-style live hardware report) ----------

/// Everything the Device Info page shows: section title and label/value rows.
#[derive(Clone, Default, Debug)]
pub struct DeviceInfo {
    pub sections: Vec<(String, Vec<(String, String)>)>,
}

fn arch_name() -> String {
    if cfg!(target_arch = "aarch64") {
        "64-bit (aarch64)".to_string()
    } else if cfg!(target_arch = "arm") {
        "32-bit (armv7)".to_string()
    } else {
        std::env::consts::ARCH.to_string()
    }
}

fn dt_root() -> &'static Path {
    Path::new("/proc/device-tree")
}

fn dt_list(rel: &str) -> Vec<String> {
    fs::read(dt_root().join(rel))
        .map(|b| b.split(|c| *c == 0).map(|s| String::from_utf8_lossy(s).trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

fn dt_string(rel: &str) -> Option<String> {
    fs::read(dt_root().join(rel)).ok().and_then(|b| {
        b.split(|c| *c == 0).map(|s| String::from_utf8_lossy(s).trim().to_string()).find(|s| !s.is_empty())
    })
}

fn dt_node_string(node: &Path, prop: &str) -> Option<String> {
    fs::read(node.join(prop)).ok().and_then(|b| {
        b.split(|c| *c == 0).map(|s| String::from_utf8_lossy(s).trim().to_string()).find(|s| !s.is_empty())
    })
}

fn dt_node_u32(node: &Path, prop: &str) -> Option<u32> {
    let b = fs::read(node.join(prop)).ok()?;
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

/// Device tree directories whose name starts with `prefix` (bounded walk).
fn dt_find_dirs(prefix: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<PathBuf>) {
        if depth == 0 {
            return;
        }
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("__") {
                continue;
            }
            if name.starts_with(prefix) {
                out.push(p);
            } else {
                walk(&p, prefix, depth - 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dt_root(), prefix, 8, &mut out);
    out
}

/// True when this device has a fingerprint sensor (SM-T295 does not: no DT
/// node, no fingerprint class/device). Used for an honest Device Info row.
pub fn has_fingerprint() -> bool {
    if !dt_find_dirs("fingerprint").is_empty() {
        return true;
    }
    let compat = dt_list("compatible").join(" ").to_lowercase();
    if compat.contains("fingerprint") || compat.contains(",fpc") {
        return true;
    }
    if Path::new("/sys/class/fingerprint").exists() {
        return true;
    }
    fs::read_dir("/dev")
        .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().to_lowercase().contains("fingerprint")))
        .unwrap_or(false)
}

fn soc_name(compat: &[String]) -> String {
    let joined = compat.join(" ").to_lowercase();
    if joined.contains("sdm429") {
        crate::i18n::tr("Qualcomm Snapdragon 429 (SDM429)")
    } else if joined.contains("sdm439") {
        crate::i18n::tr("Qualcomm Snapdragon 439 (SDM439)")
    } else if joined.contains("msm8940") {
        crate::i18n::tr("Qualcomm Snapdragon 435 (MSM8940)")
    } else if joined.contains("msm8937") {
        crate::i18n::tr("Qualcomm Snapdragon 430/435 (MSM8937)")
    } else if joined.contains("msm8953") {
        crate::i18n::tr("Qualcomm Snapdragon 450/625 (MSM8953)")
    } else if joined.contains("msm8926") || joined.contains("msm8226") {
        crate::i18n::tr("Qualcomm Snapdragon 400 (MSM8x26)")
    } else {
        compat.iter().find(|c| c.starts_with("qcom,")).cloned().unwrap_or_else(|| crate::i18n::tr("Not reported"))
    }
}

fn gpu_name(compat: &[String]) -> String {
    let joined = compat.join(" ").to_lowercase();
    if joined.contains("sdm429") {
        crate::i18n::tr("Qualcomm Adreno 504")
    } else if joined.contains("msm8937") || joined.contains("msm8940") {
        crate::i18n::tr("Qualcomm Adreno 505")
    } else if joined.contains("msm8953") {
        crate::i18n::tr("Qualcomm Adreno 506")
    } else if joined.contains("msm8926") || joined.contains("msm8226") {
        crate::i18n::tr("Qualcomm Adreno 305")
    } else if let Some(d) = gpu_dir().and_then(|d| read_trim(d.join("name"))) {
        d
    } else {
        crate::i18n::tr("Not reported")
    }
}

fn cpu_name(cores: usize) -> String {
    let info = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let (mut impl_id, mut part) = (None, None);
    for line in info.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let k = k.trim();
        let v = v.trim().strip_prefix("0x").unwrap_or(v.trim());
        let n = u32::from_str_radix(v, 16).ok();
        if k == "CPU implementer" && impl_id.is_none() {
            impl_id = n;
        }
        if k == "CPU part" && part.is_none() {
            part = n;
        }
    }
    let core = match (impl_id, part) {
        (Some(0x41), Some(0xd03)) => Some("ARM Cortex-A53"),
        (Some(0x41), Some(0xd05)) => Some("ARM Cortex-A55"),
        (Some(0x41), Some(0xd07)) => Some("ARM Cortex-A57"),
        (Some(0x41), Some(0xd08)) => Some("ARM Cortex-A72"),
        (Some(0x41), Some(0xd09)) => Some("ARM Cortex-A73"),
        (Some(0x51), Some(0x800)) | (Some(0x51), Some(0x801)) => Some("Qualcomm Kryo"),
        _ => None,
    };
    match core {
        Some(c) if cores > 0 => format!("{cores} × {c}"),
        Some(c) => c.to_string(),
        None if cores > 0 => {
            let hw = info.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim() == "Hardware").map(|(_, v)| v.trim().to_string())).filter(|s| !s.is_empty());
            match hw {
                Some(h) => format!("{cores} × {h}"),
                None => crate::i18n::tr("%1 cores").replace("%1", &cores.to_string()),
            }
        }
        None => crate::i18n::tr("Not reported"),
    }
}

fn panel_model() -> Option<String> {
    for n in dt_find_dirs("panel") {
        if let Some(c) = dt_node_string(&n, "compatible") {
            let l = c.to_lowercase();
            let name = if l.contains("ili9881") {
                "ILI9881C"
            } else if l.contains("jd9367") {
                "JD9367"
            } else {
                ""
            };
            return Some(if name.is_empty() { c } else { format!("{name} ({c})") });
        }
    }
    None
}

fn touchscreen_model() -> Option<String> {
    for n in dt_find_dirs("touchscreen") {
        let Some(c) = dt_node_string(&n, "compatible") else { continue };
        let model = c.rsplit(',').next().unwrap_or(&c).to_uppercase();
        let l = c.to_lowercase();
        if l.starts_with("focaltech") {
            return Some(format!("FocalTech {model}"));
        }
        if l.starts_with("goodix") {
            return Some(format!("Goodix {model}"));
        }
        return Some(c);
    }
    None
}

fn display_resolution() -> Option<String> {
    if let Ok(rd) = fs::read_dir("/sys/class/drm") {
        let mut cards: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                n.starts_with("card") && n.contains('-')
            })
            .collect();
        cards.sort();
        for p in cards {
            let modes = fs::read_to_string(p.join("modes")).unwrap_or_default();
            if let Some(m) = modes.lines().map(|l| l.trim()).find(|l| !l.is_empty()) {
                let dim = m.split_whitespace().next().unwrap_or(m);
                if let Some((w, h)) = dim.split_once('x').or_else(|| dim.split_once('X')) {
                    if !w.is_empty() && !h.is_empty() && w.chars().all(|c| c.is_ascii_digit()) && h.chars().all(|c| c.is_ascii_digit()) {
                        return Some(format!("{w} × {h}"));
                    }
                }
            }
        }
    }
    if let Ok(v) = fs::read_to_string("/sys/class/graphics/fb0/virtual_size") {
        if let Some((w, h)) = v.trim().split_once(',') {
            if !w.is_empty() && !h.is_empty() && w.chars().all(|c| c.is_ascii_digit()) && h.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!("{w} × {h}"));
            }
        }
    }
    None
}

fn block_size_gb(name: &str) -> Option<f64> {
    let sectors: f64 = read_trim(format!("/sys/block/{name}/size"))?.parse().ok()?;
    (sectors > 0.0).then(|| sectors * 512.0 / 1_000_000_000.0)
}

fn sensor_mp(model: &str) -> Option<&'static str> {
    match model.to_lowercase().as_str() {
        "gc8034" => Some("8 MP"),
        "gc2375h" => Some("2 MP"),
        "hi846" => Some("8 MP"),
        "imx363" => Some("12 MP"),
        "s5k3m3" => Some("13 MP"),
        _ => None,
    }
}

/// Cameras the kernel knows (V4L2 subdevices) with the device tree as fallback
/// when the sensor driver is not bound: a hardware inventory, not a driver test.
fn camera_rows() -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();
    let cams = crate::camera::list();
    if !cams.is_empty() {
        let (mut rear, mut front) = (0, 0);
        for c in cams {
            let label = if c.front {
                front += 1;
                if front == 1 {
                    crate::i18n::tr("Front camera")
                } else {
                    crate::i18n::tr("Front camera %1").replace("%1", &front.to_string())
                }
            } else {
                rear += 1;
                if rear == 1 {
                    crate::i18n::tr("Rear camera")
                } else {
                    crate::i18n::tr("Rear camera %1").replace("%1", &rear.to_string())
                }
            };
            let model = c.model.to_uppercase();
            let value = if c.max.0 > 0 && c.max.1 > 0 {
                format!("{model} · {}×{}", c.max.0, c.max.1)
            } else if let Some(m) = sensor_mp(&c.model) {
                if model.is_empty() { m.to_string() } else { format!("{model} · {m}") }
            } else if model.is_empty() {
                crate::i18n::tr("Not reported")
            } else {
                model
            };
            rows.push((label, value));
        }
        return rows;
    }
    let mut nodes = dt_find_dirs("camera-sensor");
    let mut found: Vec<(bool, String, String)> = Vec::new();
    for n in nodes.drain(..) {
        let Some(compat) = dt_node_string(&n, "compatible") else { continue };
        let model = compat.rsplit(',').next().unwrap_or(&compat).to_string();
        // orientation = 0 is the front sensor (see camera.rs)
        let front = dt_node_u32(&n, "orientation").unwrap_or(1) == 0;
        let upper = model.to_uppercase();
        let value = match sensor_mp(&model) {
            Some(m) => format!("{upper} · {m}"),
            None => upper,
        };
        found.push((front, model, value));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let (mut rear, mut front) = (0, 0);
    for (is_front, _, value) in found {
        let label = if is_front {
            front += 1;
            if front == 1 {
                crate::i18n::tr("Front camera")
            } else {
                crate::i18n::tr("Front camera %1").replace("%1", &front.to_string())
            }
        } else {
            rear += 1;
            if rear == 1 {
                crate::i18n::tr("Rear camera")
            } else {
                crate::i18n::tr("Rear camera %1").replace("%1", &rear.to_string())
            }
        };
        rows.push((label, value));
    }
    rows
}

fn iio_names() -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir("/sys/bus/iio/devices")
        .map(|rd| rd.flatten().filter_map(|e| read_trim(e.path().join("name"))).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    v.sort();
    v.dedup();
    v
}

fn sensor_proxy_present() -> bool {
    Path::new("/usr/libexec/iio-sensor-proxy").exists()
}

fn fastrpc_present() -> bool {
    ["/dev/fastrpc-sdsp", "/dev/fastrpc-adsp", "/dev/fastrpc-adsp-secure"].iter().any(|d| Path::new(d).exists())
}

fn bootloader_string() -> String {
    for p in ["chosen/bootloader", "chosen/bootloader-version", "chosen/u-boot,version"] {
        if let Some(s) = dt_string(p) {
            return s;
        }
    }
    let cmd = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    for tok in cmd.split_whitespace() {
        if let Some(v) = tok.strip_prefix("androidboot.bootloader=") {
            if !v.is_empty() {
                return v.to_string();
            }
        }
    }
    if cmd.split_whitespace().any(|t| t.to_lowercase().contains("lk2nd")) {
        return "lk2nd (mainline)".to_string();
    }
    crate::i18n::tr("Not reported")
}

fn uptime_string() -> String {
    let secs = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
        .unwrap_or(0.0) as u64;
    if secs == 0 {
        return String::new();
    }
    let d = secs / 86400;
    let h = (secs % 86400) / 3600;
    let m = (secs % 3600) / 60;
    if d > 0 {
        format!("{d}d {h}h {m}m")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

fn sensor_summary(prefix: &str) -> String {
    if iio_has(prefix) {
        crate::i18n::tr("In kernel IIO")
    } else if sensor_proxy_present() && fastrpc_present() {
        crate::i18n::tr("Sensor proxy available; sensor unconfirmed")
    } else {
        crate::i18n::tr("Not detected")
    }
}

pub fn collect_device_info(panel_rate: u32) -> DeviceInfo {
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let compat = dt_list("compatible");
    let ci = clock_info();
    let gb = |b: u64| b as f64 / 1_000_000_000.0;

    let mut sys_rows = vec![
        (crate::i18n::tr("Model"), model()),
        (crate::i18n::tr("Cheip OS"), format!("{} ({})", crate::controller::VERSION, arch_name())),
    ];
    let ids: Vec<String> = compat.iter().filter(|c| c.starts_with("samsung,") || c.starts_with("qcom,")).take(3).cloned().collect();
    if !ids.is_empty() {
        sys_rows.push((crate::i18n::tr("Device tree"), ids.join(", ")));
    }
    let up = uptime_string();
    if !up.is_empty() {
        sys_rows.push((crate::i18n::tr("Uptime"), up));
    }
    sys_rows.push((
        crate::i18n::tr("Fingerprint sensor"),
        if has_fingerprint() { crate::i18n::tr("Present") } else { crate::i18n::tr("No fingerprint sensor detected") },
    ));
    sections.push((crate::i18n::tr("System"), sys_rows));

    let mut cpu_rows = vec![(crate::i18n::tr("SoC"), soc_name(&compat)), (crate::i18n::tr("CPU"), cpu_name(ci.cores_total))];
    if ci.cores_total > 0 {
        cpu_rows.push((
            crate::i18n::tr("Cores"),
            crate::i18n::tr("%1 of %2 online").replace("%1", &ci.cores_online.to_string()).replace("%2", &ci.cores_total.to_string()),
        ));
    }
    if ci.cpu_max_mhz > 0 {
        let clock = if ci.cpu_mhz > 0 {
            crate::i18n::tr("%1 MHz now, up to %2 MHz").replace("%1", &ci.cpu_mhz.to_string()).replace("%2", &ci.cpu_max_mhz.to_string())
        } else {
            format!("{} MHz", ci.cpu_max_mhz)
        };
        cpu_rows.push((crate::i18n::tr("CPU clock"), clock));
    }
    if let Some(gov) = read_trim("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor").filter(|s| !s.is_empty()) {
        cpu_rows.push((crate::i18n::tr("CPU governor"), gov));
    }
    let temp = cpu_temp_c();
    if temp > 0 {
        cpu_rows.push((crate::i18n::tr("Temperature"), format!("{temp} °C")));
    }
    cpu_rows.push((crate::i18n::tr("GPU"), gpu_name(&compat)));
    let gpu_clock = match (ci.gpu_mhz, ci.gpu_max_mhz) {
        (Some(c), Some(m)) if m > 0 => crate::i18n::tr("%1 MHz now, up to %2 MHz").replace("%1", &c.to_string()).replace("%2", &m.to_string()),
        (Some(c), _) => format!("{c} MHz"),
        _ => String::new(),
    };
    if !gpu_clock.is_empty() {
        cpu_rows.push((crate::i18n::tr("GPU clock"), gpu_clock));
    }
    sections.push((crate::i18n::tr("Processor"), cpu_rows));

    let (used_mb, total_mb) = memory();
    let mut mem_rows = Vec::new();
    if total_mb > 0 {
        mem_rows.push((
            crate::i18n::tr("RAM"),
            crate::i18n::tr("%1 MB used of %2 MB").replace("%1", &used_mb.to_string()).replace("%2", &total_mb.to_string()),
        ));
    }
    mem_rows.push((
        crate::i18n::tr("Swap (zram)"),
        if ci.swap_total_mb > 0 {
            crate::i18n::tr("%1 MB used of %2 MB").replace("%1", &ci.swap_used_mb.to_string()).replace("%2", &ci.swap_total_mb.to_string())
        } else {
            crate::i18n::tr("Off")
        },
    ));
    sections.push((crate::i18n::tr("Memory"), mem_rows));

    let mut storage_rows = Vec::new();
    let home = crate::files::home_of_uid(10000).unwrap_or_else(crate::files::home);
    if let Some((used, total)) = crate::files::disk_usage(&home).or_else(|| crate::files::disk_usage(Path::new("/"))) {
        if total > 0 {
            storage_rows.push((
                crate::i18n::tr("Internal storage"),
                crate::i18n::tr("%1 GB used of %2 GB").replace("%1", &format!("{:.1}", gb(used))).replace("%2", &format!("{:.1}", gb(total))),
            ));
        }
    }
    if let Some(size) = block_size_gb("mmcblk0") {
        let name = read_trim("/sys/block/mmcblk0/device/name").unwrap_or_default();
        storage_rows.push((crate::i18n::tr("eMMC"), if name.is_empty() { format!("{size:.1} GB") } else { format!("{name} · {size:.1} GB") }));
    }
    if let Some(size) = block_size_gb("mmcblk1") {
        storage_rows.push((crate::i18n::tr("Memory card"), format!("{size:.1} GB")));
    }
    if !storage_rows.is_empty() {
        sections.push((crate::i18n::tr("Storage"), storage_rows));
    }

    let mut disp_rows = Vec::new();
    if let Some(panel) = panel_model() {
        disp_rows.push((crate::i18n::tr("Panel"), panel));
    }
    if let Some(res) = display_resolution() {
        disp_rows.push((crate::i18n::tr("Resolution"), res));
    }
    let hz = panel_rate;
    if hz > 0 {
        disp_rows.push((crate::i18n::tr("Refresh rate"), format!("{hz} Hz")));
    }
    if let Some(ts) = touchscreen_model() {
        disp_rows.push((crate::i18n::tr("Touchscreen"), ts));
    }
    if !disp_rows.is_empty() {
        sections.push((crate::i18n::tr("Display"), disp_rows));
    }

    let cams = camera_rows();
    if !cams.is_empty() {
        sections.push((crate::i18n::tr("Cameras"), cams));
    }

    let pi = power_info();
    let mut bat_rows = vec![
        (crate::i18n::tr("Status"), pi.status_summary()),
        (crate::i18n::tr("Health"), pi.health_summary()),
        (crate::i18n::tr("Charge cycles"), pi.cycles_summary()),
    ];
    let v = pi.voltage_now_summary();
    if !v.is_empty() {
        bat_rows.push((crate::i18n::tr("Voltage"), v));
    }
    let v = pi.voltage_ocv_summary();
    if !v.is_empty() {
        bat_rows.push((crate::i18n::tr("Open-circuit voltage"), v));
    }
    let v = pi.current_now_summary();
    if !v.is_empty() {
        bat_rows.push((crate::i18n::tr("Current"), v));
    }
    let v = pi.temp_summary();
    if !v.is_empty() {
        bat_rows.push((crate::i18n::tr("Battery temperature"), v));
    }
    let v = pi.charge_now_summary();
    if !v.is_empty() {
        bat_rows.push((crate::i18n::tr("Charge level"), v));
    }
    let v = pi.charge_full_summary();
    if !v.is_empty() {
        bat_rows.push((crate::i18n::tr("Reported full capacity"), v));
    }
    let v = pi.design_summary();
    if !v.is_empty() {
        bat_rows.push((crate::i18n::tr("Design capacity"), v));
    }
    let v = pi.charge_type_summary();
    if !v.is_empty() {
        bat_rows.push((crate::i18n::tr("Charging type"), v));
    }
    let v = pi.technology_summary();
    if !v.is_empty() {
        bat_rows.push((crate::i18n::tr("Battery technology"), v));
    }
    sections.push((crate::i18n::tr("Battery"), bat_rows));

    let mut sensor_rows = Vec::new();
    let names = iio_names();
    if !names.is_empty() {
        sensor_rows.push((crate::i18n::tr("Kernel IIO devices"), names.join(", ")));
    }
    sensor_rows.push((crate::i18n::tr("Accelerometer"), sensor_summary("in_accel")));
    sensor_rows.push((crate::i18n::tr("Ambient light"), sensor_summary("in_illuminance")));
    let prox = if has_proximity_readout() {
        crate::i18n::tr("Available for pocket mode")
    } else if iio_has("in_proximity") {
        crate::i18n::tr("Kernel device detected; no pocket mode readout")
    } else { crate::i18n::tr("Not detected") };
    sensor_rows.push((crate::i18n::tr("Proximity"), prox));
    sensor_rows.push((
        crate::i18n::tr("Sensor proxy"),
        if sensor_proxy_present() { crate::i18n::tr("Installed") } else { crate::i18n::tr("Not installed") },
    ));
    sections.push((crate::i18n::tr("Sensors"), sensor_rows));

    let mut conn_rows = Vec::new();
    let wifi = class_dirs("net").into_iter().find(|d| d.join("wireless").exists() || d.join("phy80211").exists());
    match wifi {
        Some(d) => {
            let name = d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let mac = read_trim(d.join("address")).unwrap_or_default();
            conn_rows.push((crate::i18n::tr("Wi-Fi"), if mac.is_empty() { name } else { format!("{name} · {mac}") }));
        }
        None => conn_rows.push((crate::i18n::tr("Wi-Fi"), crate::i18n::tr("Not detected"))),
    }
    let bt = Path::new("/sys/class/bluetooth/hci0");
    if bt.exists() {
        let addr = read_trim(bt.join("address")).unwrap_or_default();
        let present = crate::i18n::tr("Present");
        conn_rows.push((crate::i18n::tr("Bluetooth"), if addr.is_empty() { present } else { format!("{present} · {addr}") }));
    } else {
        conn_rows.push((crate::i18n::tr("Bluetooth"), crate::i18n::tr("Not detected")));
    }
    conn_rows.push((crate::i18n::tr("Cellular"), if has_cell() { crate::i18n::tr("Present") } else { crate::i18n::tr("Not detected") }));
    conn_rows.push((crate::i18n::tr("GPS"), if has_gps() { crate::i18n::tr("Present") } else { crate::i18n::tr("Not detected") }));
    sections.push((crate::i18n::tr("Connectivity"), conn_rows));

    let mut sw_rows = Vec::new();
    let k = kernel();
    if !k.is_empty() {
        sw_rows.push((crate::i18n::tr("Kernel"), k));
    }
    if let Some(v) = read_trim("/proc/version").filter(|s| !s.is_empty()) {
        sw_rows.push((crate::i18n::tr("Kernel build"), v));
    }
    sw_rows.push((crate::i18n::tr("Bootloader"), bootloader_string()));
    sw_rows.push((crate::i18n::tr("Architecture"), arch_name()));
    sw_rows.push((crate::i18n::tr("Cheip OS build"), format!("cheip-{}-mainline", crate::controller::VERSION)));
    sections.push((crate::i18n::tr("Software"), sw_rows));

    DeviceInfo { sections }
}

/// CPU and graphics clocks, cores, swap: Settings > System
#[derive(Clone, Default, Debug)]
pub struct ClockInfo {
    pub cores_online: usize,
    pub cores_total: usize,
    pub cpu_mhz: i32,
    pub cpu_max_mhz: i32,
    pub gpu_mhz: Option<i32>,
    pub gpu_max_mhz: Option<i32>,
    pub swap_used_mb: i32,
    pub swap_total_mb: i32,
}

fn cpu_list_count(s: &str) -> usize {
    s.trim()
        .split(',')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('-') {
            Some((a, b)) => b.parse::<usize>().unwrap_or(0).saturating_sub(a.parse::<usize>().unwrap_or(0)) + 1,
            None => 1,
        })
        .sum()
}

fn gpu_dir() -> Option<PathBuf> {
    for d in class_dirs("devfreq") {
        let name = read_trim(d.join("name")).unwrap_or_default().to_lowercase() + &d.to_string_lossy().to_lowercase();
        if name.contains("gpu") || name.contains("kgsl") || name.contains("adreno") {
            return Some(d);
        }
    }
    None
}

pub fn clock_info() -> ClockInfo {
    let cpu = Path::new("/sys/devices/system/cpu");
    let online = read_trim(cpu.join("online")).map(|s| cpu_list_count(&s)).unwrap_or(1);
    let total = read_trim(cpu.join("present")).map(|s| cpu_list_count(&s)).unwrap_or(online).max(online);
    let khz = |p: PathBuf| read_trim(p).and_then(|v| v.parse::<i64>().ok());
    let mut cur = 0i64;
    for i in 0..total {
        if let Some(f) = khz(cpu.join(format!("cpu{i}/cpufreq/scaling_cur_freq"))) {
            cur = cur.max(f);
        }
    }
    let max = (0..total).filter_map(|i| khz(cpu.join(format!("cpu{i}/cpufreq/scaling_max_freq")))).max().unwrap_or(0);
    let (gpu_mhz, gpu_max_mhz) = match gpu_dir() {
        Some(d) => (khz(d.join("cur_freq")).map(|h| (h / 1_000_000) as i32), khz(d.join("max_freq")).map(|h| (h / 1_000_000) as i32)),
        None => {
            let k = Path::new("/sys/class/kgsl/kgsl-3d0");
            (khz(k.join("gpuclk")).map(|h| (h / 1_000_000) as i32), khz(k.join("max_gpuclk")).map(|h| (h / 1_000_000) as i32))
        }
    };
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let field = |name: &str| -> i64 { info.lines().find(|l| l.starts_with(name)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()).unwrap_or(0) };
    let (st, sf) = (field("SwapTotal:"), field("SwapFree:"));
    ClockInfo {
        cores_online: online,
        cores_total: total,
        cpu_mhz: (cur / 1000) as i32,
        cpu_max_mhz: (max / 1000) as i32,
        gpu_mhz,
        gpu_max_mhz,
        swap_used_mb: ((st - sf) / 1024) as i32,
        swap_total_mb: (st / 1024) as i32,
    }
}

/// Battery Saver as the system has it (the helper keeps this flag)
pub fn saver_on() -> bool {
    Path::new("/var/lib/cheip/saver").exists()
}

/// (usata MB, totale MB)
pub fn memory() -> (i32, i32) {
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let field = |name: &str| -> i64 {
        info.lines()
            .find(|l| l.starts_with(name))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    let total = field("MemTotal:");
    let avail = field("MemAvailable:");
    (((total - avail) / 1024) as i32, (total / 1024) as i32)
}

/// RAM Android really holds, in MB: the anonymous memory of the container's
/// cgroup (what the kernel charges to it). Adding up every process's RSS
/// counted the shared Android libraries once per process, so Android looked
/// as big as all the RAM and the recent apps said "System 1 MB" (05/12)
pub fn android_memory() -> i32 {
    let mut cg_path: Option<String> = None;
    if let Ok(it) = fs::read_dir("/proc") {
        for e in it.flatten() {
            let name = e.file_name();
            let Some(pid) = name.to_str() else { continue };
            if !pid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let comm = fs::read_to_string(e.path().join("comm")).unwrap_or_default();
            if comm.trim() != "system_server" {
                continue;
            }
            let cg = fs::read_to_string(e.path().join("cgroup")).unwrap_or_default();
            if let Some(path) = cg.lines().find_map(|l| l.strip_prefix("0::")) {
                // the container's own group: the first part of the path with
                // "lxc" or "waydroid" in it, not the process's subgroup
                let mut acc = String::new();
                for part in path.split('/').filter(|p| !p.is_empty()) {
                    acc.push('/');
                    acc.push_str(part);
                    if part.contains("lxc") || part.contains("waydroid") {
                        break;
                    }
                }
                cg_path = Some(acc);
            }
            break;
        }
    }
    let Some(cg) = cg_path else { return 0 };
    let stat = fs::read_to_string(format!("/sys/fs/cgroup{cg}/memory.stat")).unwrap_or_default();
    let get = |k: &str| -> i64 {
        stat.lines().find(|l| l.split_whitespace().next() == Some(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()).unwrap_or(0)
    };
    let mb = ((get("anon") + get("shmem") + get("kernel")) / 1048576) as i32;
    if mb > 0 {
        return mb;
    }
    // the container's group has no memory controller (lxc could not enable
    // it on the phone, 05/12): add up each Android process's proportional
    // share instead (PSS: shared pages split between the processes using them)
    let mut kb: i64 = 0;
    if let Ok(it) = fs::read_dir("/proc") {
        for e in it.flatten() {
            let name = e.file_name();
            let Some(pid) = name.to_str() else { continue };
            if !pid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let pcg = fs::read_to_string(e.path().join("cgroup")).unwrap_or_default();
            if !pcg.contains("waydroid") {
                continue;
            }
            let r = fs::read_to_string(e.path().join("smaps_rollup")).unwrap_or_default();
            if let Some(v) = r.lines().find(|l| l.starts_with("Pss:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<i64>().ok()) {
                kb += v;
            }
        }
    }
    (kb / 1024) as i32
}

/// Android asleep with no app open: push the memory of its processes into
/// the compressed swap (MADV_PAGEOUT through process_madvise). The container's
/// group has no memory controller on the phone, so "memory.reclaim" on it did
/// nothing and a sleeping Android kept 300 MB (05/12). Returns the MB asked
#[cfg(feature = "native")]
pub fn page_out_android() -> i64 {
    const MADV_PAGEOUT: libc::c_int = 21;
    let mut asked: i64 = 0;
    let Ok(it) = fs::read_dir("/proc") else { return 0 };
    for e in it.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str() else { continue };
        let Ok(pid_n) = pid.parse::<libc::c_int>() else { continue };
        let cg = fs::read_to_string(e.path().join("cgroup")).unwrap_or_default();
        if !cg.contains("waydroid") {
            continue;
        }
        let maps = fs::read_to_string(e.path().join("maps")).unwrap_or_default();
        // private writable memory with no file behind it: heaps, stacks,
        // the Java heap ([anon:dalvik-...])
        let mut iov: Vec<libc::iovec> = Vec::new();
        for l in maps.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 5 || !f[1].starts_with("rw") || !f[1].ends_with('p') {
                continue;
            }
            if f.len() >= 6 && !(f[5].starts_with("[heap") || f[5].starts_with("[anon") || f[5].starts_with("[stack")) {
                continue;
            }
            let Some((a, b)) = f[0].split_once('-') else { continue };
            let (Ok(a), Ok(b)) = (usize::from_str_radix(a, 16), usize::from_str_radix(b, 16)) else { continue };
            if b > a {
                asked += (b - a) as i64;
                iov.push(libc::iovec { iov_base: a as *mut libc::c_void, iov_len: b - a });
            }
        }
        if iov.is_empty() {
            continue;
        }
        unsafe {
            let fd = libc::syscall(libc::SYS_pidfd_open, pid_n, 0) as libc::c_int;
            if fd < 0 {
                continue;
            }
            for chunk in iov.chunks(512) {
                libc::syscall(libc::SYS_process_madvise, fd, chunk.as_ptr(), chunk.len(), MADV_PAGEOUT, 0);
            }
            libc::close(fd);
        }
    }
    asked / 1048576
}

pub fn model() -> String {
    read_trim("/proc/device-tree/model").unwrap_or_else(|| "Development PC".into())
}

pub fn kernel() -> String {
    read_trim("/proc/sys/kernel/osrelease").unwrap_or_default()
}

/// A real sound card (not just the dummy/none): /proc/asound/cards lists it
pub fn has_audio() -> bool {
    fs::read_to_string("/proc/asound/cards").map(|c| c.lines().any(|l| l.contains('[') && !l.contains("Dummy"))).unwrap_or(false)
}

/// Industrial I/O sensors by what they measure (in_illuminance, in_accel...)
fn iio_has(prefix: &str) -> bool {
    fs::read_dir("/sys/bus/iio/devices")
        .map(|d| d.flatten().any(|e| fs::read_dir(e.path()).map(|f| f.flatten().any(|x| x.file_name().to_string_lossy().starts_with(prefix))).unwrap_or(false)))
        .unwrap_or(false)
}

/// In sysfs (IIO) or behind iio-sensor-proxy (a DSP's sensors)
pub fn has_light_sensor() -> bool {
    iio_has("in_illuminance") || crate::sensorproxy::has("HasAmbientLight")
}

pub fn has_accelerometer() -> bool {
    iio_has("in_accel") || crate::sensorproxy::has("HasAccelerometer")
}

/// A buffered IIO channel alone cannot answer the one-shot pocket check.
pub fn has_proximity_readout() -> bool {
    let direct = fs::read_dir("/sys/bus/iio/devices").is_ok_and(|it| it.flatten().any(|e| {
        let p = e.path();
        let name = read_trim(p.join("name")).unwrap_or_default().to_lowercase();
        (name.contains("smgr") || name.contains("prox")) &&
            ["in_proximity_raw", "in_proximity0_raw", "in_proximity_input"].iter().any(|f| p.join(f).exists())
    }));
    direct || crate::sensorproxy::has_proximity()
}

/// On-demand Smart Pocket Mode check using SM-T295 `qcom-smgr-prox` IIO or
/// iio-sensor-proxy. Never polls continuously (0 MB idle RAM / 0 battery overhead).
/// Returns true ONLY when a proximity sensor affirmatively reports near/covered.
pub fn proximity_near() -> bool {
    if let Ok(it) = fs::read_dir("/sys/bus/iio/devices") {
        for e in it.flatten() {
            let p = e.path();
            let name = read_trim(p.join("name")).unwrap_or_default().to_lowercase();
            let raw = read_trim(p.join("in_proximity_raw"))
                .or_else(|| read_trim(p.join("in_proximity0_raw")))
                .or_else(|| read_trim(p.join("in_proximity_input")));
            if let Some(v) = raw.and_then(|s| s.parse::<f32>().ok()) {
                // qcom-smgr-prox reports distance in cm/mm (0 = covered/near, >0 = far)
                if name.contains("smgr") || name.contains("prox") {
                    return v <= 1.0;
                }
            }
        }
    }
    crate::sensorproxy::proximity_near().unwrap_or(false)
}

/// A GNSS receiver the kernel exposes
pub fn has_gps() -> bool {
    fs::read_dir("/dev").map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("gnss"))).unwrap_or(false)
}

pub fn has_backlight() -> bool {
    backlight_dir().is_some()
}

fn backlight_dir() -> Option<PathBuf> {
    class_dirs("backlight").into_iter().next()
}

pub fn brightness() -> Option<f32> {
    let d = backlight_dir()?;
    let cur: f32 = read_trim(d.join("brightness"))?.parse().ok()?;
    let max: f32 = read_trim(d.join("max_brightness"))?.parse().ok()?;
    Some(if max > 0.0 { cur / max } else { 1.0 })
}

/// Spegne o riaccende il pannello (bl_power: 0 acceso, 4 spento)
pub fn set_screen(on: bool) {
    if let Some(d) = backlight_dir() {
        let _ = fs::write(d.join("bl_power"), if on { "0" } else { "4" });
    }
    set_key_lights(on);
}

/// The light of the hardware keys (capacitive Menu and Back beside Home,
/// a keyboard backlight) follows the screen
pub fn set_key_lights(on: bool) {
    for d in class_dirs("leds") {
        let n = d.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
        if n.contains("touchkey") || n.contains("button-backlight") || n.ends_with("kbd_backlight") {
            let max = read_trim(d.join("max_brightness")).unwrap_or_else(|| "1".into());
            let _ = fs::write(d.join("brightness"), if on { max } else { "0".into() });
        }
    }
}

fn cached_backlight() -> Option<&'static (PathBuf, f32)> {
    static BL: std::sync::OnceLock<Option<(PathBuf, f32)>> = std::sync::OnceLock::new();
    BL.get_or_init(|| {
        let d = backlight_dir()?;
        let max = read_trim(d.join("max_brightness")).and_then(|m| m.parse::<f32>().ok())?;
        (max > 0.0).then(|| (d.join("brightness"), max))
    })
    .as_ref()
}

pub fn set_brightness(v: f32) {
    use std::sync::atomic::{AtomicI64, Ordering};
    static LAST_HW: AtomicI64 = AtomicI64::new(-1);
    if let Some((path, max)) = cached_backlight() {
        let val = ((v.clamp(0.02, 1.0)) * *max).round() as i64;
        if LAST_HW.swap(val, Ordering::Relaxed) != val {
            let _ = fs::write(path, val.to_string());
        }
    }
}

fn torch_dir() -> Option<PathBuf> {
    class_dirs("leds").into_iter().find(|d| {
        let n = d.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
        n.contains("torch") || n.contains("flash")
    })
}

pub fn has_hw_torch() -> bool {
    torch_dir().is_some()
}

pub fn set_torch(on: bool) {
    if let Some(d) = torch_dir() {
        let max = read_trim(d.join("max_brightness")).unwrap_or_else(|| "1".into());
        let _ = fs::write(d.join("brightness"), if on { max } else { "0".into() });
    }
}

/// Esegue un comando ignorando gli errori (manca sul PC, fallisce senza permessi)
pub fn run(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd).args(args).status().map(|s| s.success()).unwrap_or(false)
}

/// Azioni che richiedono root: passano dall'helper con regola doas
pub fn helper(args: &[&str]) -> bool {
    let mut full = vec!["/usr/libexec/cheip/cheip-helper"];
    full.extend_from_slice(args);
    run("doas", &full)
}

/// A marker file of Cheip OS in /var/lib/cheip, set or cleared. The shell
/// is a normal user and that folder is root's: the helper does it (only the
/// few names it knows)
pub fn flag(name: &str, on: bool) -> bool {
    let p = Path::new("/var/lib/cheip").join(name);
    let direct = if on { fs::write(&p, b"1").is_ok() } else { !p.exists() || fs::remove_file(&p).is_ok() };
    direct || helper(&["flag", if on { "set" } else { "clear" }, name])
}

/// A tablet (the shorter side of the screen is 600 px or more at the default
/// display size): texts say "tablet" where they said "phone"
pub static TABLET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "phone" or "tablet": what this device is called in texts
pub fn dev_word() -> &'static str {
    if TABLET.load(std::sync::atomic::Ordering::Relaxed) { "tablet" } else { "phone" }
}

/// A text written for a phone, as it reads on this device. Only the word
/// for the device itself changes: Windows Phone, the Phone app, headphones
/// and phone numbers stay
pub fn dev_text(t: &str) -> String {
    if !TABLET.load(std::sync::atomic::Ordering::Relaxed) || !t.contains("phone") {
        return t.to_string();
    }
    let mut out = String::with_capacity(t.len() + 8);
    let mut rest = t;
    while let Some(i) = rest.find("phone") {
        let before = rest[..i].chars().last();
        let after = &rest[i + 5..];
        let own = before.map_or(true, |c| !c.is_alphanumeric())
            && !after.starts_with(" number") && !after.starts_with('s') && !after.chars().next().is_some_and(|c| c.is_alphanumeric());
        out.push_str(&rest[..i]);
        out.push_str(if own { "tablet" } else { "phone" });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// dev_text for the fixed texts in the code: the changed text is kept, so
/// it can be handed out like the text it replaces
pub fn dev_str(t: &'static str) -> &'static str {
    if !TABLET.load(std::sync::atomic::Ordering::Relaxed) || !t.contains("phone") {
        return t;
    }
    static KEPT: std::sync::Mutex<Vec<(&'static str, &'static str)>> = std::sync::Mutex::new(Vec::new());
    let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, v)) = k.iter().find(|(a, _)| *a == t) {
        return v;
    }
    let v: &'static str = Box::leak(dev_text(t).into_boxed_str());
    k.push((t, v));
    v
}

/// A Windows Phone system next to this one (its EFIESP partition): the
/// "Restart into Windows Phone" entry is offered only then
pub fn has_windows_boot() -> bool {
    static WIN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WIN.get_or_init(|| std::fs::read_dir("/sys/class/block")
        .map(|it| it.flatten().any(|d| std::fs::read_to_string(d.path().join("uevent")).map(|u| u.lines().any(|l| l == "PARTNAME=EFIESP")).unwrap_or(false)))
        .unwrap_or(false))
}

/// Like helper_out, but keeps the first line of stderr so the UI can say
/// what actually went wrong (printer not configured, lpadmin refused, ...)
pub fn helper_try(args: &[&str]) -> Result<String, String> {
    let mut full = vec!["/usr/libexec/cheip/cheip-helper"];
    full.extend_from_slice(args);
    let o = Command::new("doas").args(&full).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        let e = String::from_utf8_lossy(&o.stderr);
        let line = e.lines().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or("command failed");
        Err(line.chars().take(140).collect())
    }
}

/// The helper's output (Android queries): None when it failed
pub fn helper_out(args: &[&str]) -> Option<String> {
    helper_try(args).ok()
}

/// Android's keyboard on text fields: one setting inside Android, set once
fn android_ime_once() {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(home) = std::env::var_os("HOME") else { return };
    let flag = PathBuf::from(home).join(".local/state/cheip-android-ime");
    if flag.exists() {
        return;
    }
    std::thread::spawn(move || {
        if helper(&["android", "ime"]) {
            let _ = fs::write(flag, "1");
        }
    });
}

/// Android has finished booting. Its processes are visible in our /proc:
/// system_server plus the System UI or the launcher means the boot is done.
/// No root, no Python, cheap enough to ask every few seconds. If the
/// container hides them, the helper asks Android itself
pub fn android_booted() -> bool {
    let mut server = false;
    let mut ui = false;
    if let Ok(rd) = fs::read_dir("/proc") {
        for e in rd.flatten() {
            let name = e.file_name();
            if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(c) = fs::read(e.path().join("cmdline")) else { continue };
            let first = c.split(|b| *b == 0).next().unwrap_or(&[]);
            match first {
                b"system_server" => server = true,
                b"com.android.systemui" | b"com.android.launcher3" => ui = true,
                _ => {}
            }
            if server && ui {
                android_ime_once();
                return true;
            }
        }
    }
    // system_server is up but the UI is not visible to us: ask Android.
    // Nothing visible at all (a /proc that hides other users): ask Android
    // one time in four
    static ASKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if server || ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 4 == 3 {
        return helper(&["android", "booted"]);
    }
    false
}

/// A wireless network interface exists (driver and firmware loaded)
/// Associated to a network: a wireless interface that is up with carrier
pub fn wifi_connected() -> bool {
    class_dirs("net").iter().any(|d| {
        (d.join("wireless").exists() || d.join("phy80211").exists())
            && std::fs::read_to_string(d.join("operstate")).map(|v| v.trim() == "up").unwrap_or(false)
            && std::fs::read_to_string(d.join("carrier")).map(|v| v.trim() == "1").unwrap_or(false)
    })
}

/// Signal bars 1..4 of the connected Wi-Fi network: the kernel's
/// /proc/net/wireless level (dBm), else NetworkManager's 0..100 signal
pub fn wifi_level() -> i32 {
    if let Ok(t) = std::fs::read_to_string("/proc/net/wireless") {
        for l in t.lines().skip(2) {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() > 3 && f[0].starts_with("wlan") {
                if let Ok(dbm) = f[3].trim_end_matches('.').parse::<f32>() {
                    if dbm < 0.0 && dbm > -110.0 {
                        return if dbm >= -55.0 { 4 } else if dbm >= -65.0 { 3 } else if dbm >= -75.0 { 2 } else { 1 };
                    }
                }
            }
        }
    }
    // nmcli is slow to start (D-Bus): ask at most every 30 s, keep the answer
    use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    static LEVEL: AtomicI32 = AtomicI32::new(3);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if now.saturating_sub(LAST.load(Ordering::Relaxed)) < 30 {
        return LEVEL.load(Ordering::Relaxed);
    }
    LAST.store(now, Ordering::Relaxed);
    let out = Command::new("nmcli").args(["-t", "-f", "IN-USE,SIGNAL", "device", "wifi", "list", "--rescan", "no"]).output();
    if let Ok(o) = out {
        for l in String::from_utf8_lossy(&o.stdout).lines() {
            if let Some(v) = l.strip_prefix("*:").and_then(|v| v.trim().parse::<i32>().ok()) {
                let lv = if v >= 75 { 4 } else if v >= 50 { 3 } else if v >= 25 { 2 } else { 1 };
                LEVEL.store(lv, Ordering::Relaxed);
                return lv;
            }
        }
    }
    LEVEL.load(Ordering::Relaxed)
}

/// Swap split in MB: (compressed RAM used, its size, swap files used, their size)
pub fn swap_parts() -> (i64, i64, i64, i64) {
    let mut v = (0, 0, 0, 0);
    for l in fs::read_to_string("/proc/swaps").unwrap_or_default().lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 4 {
            continue;
        }
        let size = f[2].parse::<i64>().unwrap_or(0) / 1024;
        let used = f[3].parse::<i64>().unwrap_or(0) / 1024;
        if f[0].contains("zram") {
            v.0 += used;
            v.1 += size;
        } else {
            v.2 += used;
            v.3 += size;
        }
    }
    v
}

pub fn has_wifi() -> bool {
    class_dirs("net").iter().any(|d| d.join("wireless").exists() || d.join("phy80211").exists())
}

/// A mobile data interface exists
/// A Bluetooth device connected: the kernel lists each link as hci0:N
pub fn bt_connected() -> bool {
    std::fs::read_dir("/sys/class/bluetooth")
        .map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().contains(':')))
        .unwrap_or(false)
}

pub fn has_cell() -> bool {
    if class_dirs("net").iter().any(|d| {
        let n = d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        n.starts_with("rmnet") || n.starts_with("wwan")
    }) {
        return true;
    }
    // Qualcomm SDM429/MSM89x7 modems expose AT/QMI control ports under /sys/class/wwan/
    // even before a packet data netdev (rmnet/wwan0) comes up.
    !class_dirs("wwan").is_empty()
}

/// Live SoC / CPU temperature in whole °C from Linux thermal_zone sysfs (0 if unavailable).
pub fn cpu_temp_c() -> i32 {
    let mut best = 0i32;
    for z in class_dirs("thermal") {
        let name = z.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if !name.starts_with("thermal_zone") {
            continue;
        }
        let kind = read_trim(z.join("type")).unwrap_or_default().to_lowercase();
        let Some(raw) = read_trim(z.join("temp")).and_then(|s| s.parse::<i32>().ok()) else { continue };
        let c = if raw > 1000 { raw / 1000 } else { raw };
        if !(10..=115).contains(&c) {
            continue;
        }
        if kind.contains("cpu") || kind.contains("tsens") || kind.contains("soc") {
            return c;
        }
        best = best.max(c);
    }
    best
}

/// One line with what the phone is really doing: cores, clock, load, power and network devices
pub fn diag_line(shell_cpu: Option<f32>) -> String {
    let online = read_trim("/sys/devices/system/cpu/online").unwrap_or_else(|| "?".into());
    let khz = |f: &str| read_trim(format!("/sys/devices/system/cpu/cpu0/cpufreq/{f}")).and_then(|v| v.parse::<u64>().ok()).map(|k| k / 1000);
    let mhz = match khz("scaling_cur_freq") {
        Some(c) => format!("{c}/{} MHz {}", khz("cpuinfo_max_freq").unwrap_or(0),
            read_trim("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor").unwrap_or_default()),
        None => "no cpufreq".into(),
    };
    let smp = read_trim("/var/log/cheip-smp.txt").unwrap_or_default();
    let load = read_trim("/proc/loadavg").map(|l| l.split_whitespace().take(3).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let names = |c: &str| class_dirs(c).iter().filter_map(|d| d.file_name().map(|n| n.to_string_lossy().to_string())).collect::<Vec<_>>().join(",");
    let shell = shell_cpu.map(|c| format!(" | shell {c:.0}%")).unwrap_or_default();
    format!(
        "{} | sound [{}] | cpu {online} {mhz} {smp} | load {load}{shell} | {} | power [{}] vbat {} | net [{}] | rproc [{}] | input [{}]",
        usb_diag(),
        fs::read_to_string("/proc/asound/cards").map(|c| c.lines().filter(|l| l.contains('[')).map(|l| l.trim().to_string()).collect::<Vec<_>>().join(",")).unwrap_or_else(|_| "no ALSA".into()),
        std::env::var("SLINT_BACKEND").unwrap_or_default(),
        class_dirs("power_supply")
            .iter()
            .map(|d| {
                let n = d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let st = read_trim(d.join("status")).unwrap_or_default();
                let on = read_trim(d.join("online")).unwrap_or_default();
                format!("{}{}{}", n.trim_start_matches("smbb-"), if st.is_empty() { String::new() } else { format!(":{st}") }, if on.is_empty() { String::new() } else { format!(":on{on}") })
            })
            .collect::<Vec<_>>()
            .join(","),
        vbat_mv().map(|v| format!("{v}mV")).unwrap_or_else(|| "?".into()),
        names("net"),
        names("remoteproc"),
        class_dirs("input").iter().filter_map(|d| read_trim(d.join("name"))).collect::<Vec<_>>().join(","),
    )
}

/// USB gadget state: controller, its state, and which gadget is bound to it
fn usb_diag() -> String {
    let udc = class_dirs("udc")
        .iter()
        .map(|d| format!("{}={}", d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), read_trim(d.join("state")).unwrap_or_default()))
        .collect::<Vec<_>>()
        .join(",");
    let bound = fs::read_dir("/sys/kernel/config/usb_gadget")
        .map(|it| it.flatten().filter_map(|g| read_trim(g.path().join("UDC")).map(|u| format!("{}:{}", g.file_name().to_string_lossy(), u))).collect::<Vec<_>>().join(","))
        .unwrap_or_else(|_| "no configfs".into());
    let usbin = class_dirs("power_supply").iter().find(|d| d.ends_with("smbb-usbin")).and_then(|d| read_trim(d.join("online"))).unwrap_or_default();
    format!("usb udc[{udc}] gadget[{bound}] vbus {usbin}")
}

/// Total CPU ticks used by this process (utime + stime)
/// CPU use per thread of this process since the last call: "name:tid 45%, ..."
pub fn thread_cpu() -> String {
    use std::collections::HashMap;
    static PREV: std::sync::Mutex<Option<(web_time::Instant, HashMap<String, u64>)>> = std::sync::Mutex::new(None);
    let mut now_map = HashMap::new();
    if let Ok(rd) = fs::read_dir("/proc/self/task") {
        for e in rd.flatten() {
            let tid = e.file_name().to_string_lossy().to_string();
            let Ok(st) = fs::read_to_string(e.path().join("stat")) else { continue };
            let (Some(a), Some(b)) = (st.find('('), st.rfind(')')) else { continue };
            let name = st[a + 1..b].to_string();
            let f: Vec<&str> = st[b + 2..].split_whitespace().collect();
            let t = f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            now_map.insert(format!("{name}:{tid}"), t);
        }
    }
    let now = web_time::Instant::now();
    let mut prev = PREV.lock().unwrap_or_else(|e| e.into_inner());
    let out = match prev.as_ref() {
        Some((t0, old)) => {
            let secs = now.duration_since(*t0).as_secs_f64().max(0.1);
            let mut v: Vec<(String, f64)> = now_map.iter().map(|(k, t)| (k.clone(), (t.saturating_sub(*old.get(k).unwrap_or(t))) as f64 / secs)).collect();
            v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            // USER_HZ is 100 on ARM Linux: ticks per second = percent of one core
            v.iter().take(4).map(|(k, p)| format!("{k} {p:.0}%")).collect::<Vec<_>>().join(", ")
        }
        None => "measuring…".into(),
    };
    *prev = Some((now, now_map));
    out
}

pub fn self_ticks() -> Option<u64> {
    let s = fs::read_to_string("/proc/self/stat").ok()?;
    let rest = &s[s.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?)
}

pub fn wifi_on() -> bool {
    crate::radios::nm(&["radio", "wifi"]).as_deref() == Some("enabled")
}

pub fn waydroid_installed() -> bool {
    Path::new("/usr/bin/waydroid").exists()
}

/// The Android container is up. No "waydroid status": that is a Python
/// program and every call took a whole core for a second (lag spikes every
/// 30 s). The container shows up as an lxc process or cgroup instead
pub fn waydroid_running() -> bool {
    if Path::new("/sys/fs/cgroup/lxc.payload.waydroid").exists() || Path::new("/sys/fs/cgroup/lxc/waydroid").exists() {
        return true;
    }
    fs::read_dir("/proc").map(|rd| rd.flatten().any(|e| {
        let n = e.file_name();
        n.to_string_lossy().bytes().all(|b| b.is_ascii_digit())
            && fs::read(e.path().join("cmdline")).map(|c| {
                let c = String::from_utf8_lossy(&c);
                c.contains("lxc-start") && c.contains("waydroid")
            }).unwrap_or(false)
    })).unwrap_or(false)
}

/// App Android installate: Waydroid crea un .desktop per ognuna.
/// (pacchetto, nome, percorso icona)
/// Packages that come with the Android image (LineageOS for Waydroid)
pub fn is_android_system_app(pkg: &str) -> bool {
    const PREFIXES: [&str; 6] = ["com.android.", "org.lineageos.", "android.", "com.google.android.", "org.codeaurora.", "com.qualcomm."];
    PREFIXES.iter().any(|p| pkg.starts_with(p))
}

pub fn android_apps() -> Vec<(String, String, Option<PathBuf>)> {
    let mut out = Vec::new();
    let Some(home) = std::env::var_os("HOME") else { return out };
    let dir = Path::new(&home).join(".local/share/applications");
    if let Ok(it) = fs::read_dir(dir) {
        for e in it.flatten() {
            let fname = e.file_name().to_string_lossy().to_string();
            let Some(pkg) = fname.strip_prefix("waydroid.").and_then(|s| s.strip_suffix(".desktop")) else { continue };
            // Android's own apps (its settings, contacts, gallery…) are not
            // shown: only the apps the user installed (0.5.2 filled the home)
            if is_android_system_app(pkg) {
                continue;
            }
            let content = fs::read_to_string(e.path()).unwrap_or_default();
            let name = content
                .lines()
                .find_map(|l| l.strip_prefix("Name="))
                .unwrap_or(pkg)
                .to_string();
            let icon = content
                .lines()
                .find_map(|l| l.strip_prefix("Icon="))
                .map(PathBuf::from)
                .filter(|p| p.is_absolute() && p.exists());
            out.push((pkg.to_string(), name, icon));
        }
    }
    out.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    out
}

// ---------- Wi-Fi ----------

#[derive(Clone, Debug, PartialEq)]
pub struct WifiNet {
    pub ssid: String,
    pub signal: i32,
    pub secure: bool,
    pub active: bool,
}

/// nmcli -t usa ':' come separatore e '\:' per i due punti dentro i valori
pub fn split_terse(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut esc = false;
    for c in line.chars() {
        if esc {
            out.last_mut().unwrap().push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == ':' {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(c);
        }
    }
    out
}

/// Output di: nmcli -t -f IN-USE,SSID,SIGNAL,SECURITY dev wifi list
pub fn parse_wifi(s: &str) -> Vec<WifiNet> {
    let mut v: Vec<WifiNet> = Vec::new();
    for line in s.lines() {
        let f = split_terse(line);
        if f.len() < 4 || f[1].is_empty() {
            continue;
        }
        let net = WifiNet {
            active: f[0].trim() == "*",
            ssid: f[1].clone(),
            signal: f[2].parse().unwrap_or(0),
            secure: !f[3].trim().is_empty() && f[3].trim() != "--",
        };
        // Stessa rete su più access point: teniamo il segnale migliore
        match v.iter_mut().find(|n| n.ssid == net.ssid && n.secure == net.secure) {
            Some(n) => {
                n.signal = n.signal.max(net.signal);
                n.active |= net.active;
            }
            None => v.push(net),
        }
    }
    v.sort_by(|a, b| b.active.cmp(&a.active).then(b.signal.cmp(&a.signal)));
    v
}

/// Lumia MSM8x26 wcnss firmware cannot scan off-channel while associated
fn is_lumia_wcnss() -> bool {
    fs::read("/proc/device-tree/compatible")
        .map(|b| {
            let s = String::from_utf8_lossy(&b);
            s.contains("qcom,msm8226") || s.contains("qcom,msm8926")
        })
        .unwrap_or(false)
}

/// Fresh Wi-Fi scan; only skip active rescan when connected on Lumia MSM8x26
pub fn wifi_scan() -> Vec<WifiNet> {
    let rescan = if wifi_connected() && is_lumia_wcnss() { "no" } else { "yes" };
    Command::new("nmcli")
        .args(["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "dev", "wifi", "list", "--rescan", rescan])
        .output()
        .map(|o| parse_wifi(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

/// What Battery Saver does on this phone, the same plan cheip-helper
/// applies: (cores left on, cores in all, top speed in kHz). One cluster:
/// half the cores; big.LITTLE: only the slowest cluster. Top speed: the
/// highest step at or below 67% of that cluster's own top
pub fn saver_plan() -> (usize, usize, u32) {
    let c = Path::new("/sys/devices/system/cpu");
    let total = fs::read_dir(c)
        .map(|rd| rd.flatten().filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.strip_prefix("cpu").map(|r| !r.is_empty() && r.chars().all(|x| x.is_ascii_digit())).unwrap_or(false)
        }).count())
        .unwrap_or(4)
        .max(1);
    let mut pols: Vec<PathBuf> = fs::read_dir(c.join("cpufreq"))
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.file_name().map(|n| n.to_string_lossy().starts_with("policy")).unwrap_or(false)).collect())
        .unwrap_or_default();
    if pols.is_empty() {
        pols.push(c.join("cpu0/cpufreq"));
    }
    let num = |p: &Path, f: &str| -> u32 { fs::read_to_string(p.join(f)).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0) };
    let slow = pols.iter().min_by_key(|p| num(p, "cpuinfo_max_freq")).cloned().unwrap_or_else(|| c.join("cpu0/cpufreq"));
    let on = if pols.len() > 1 {
        let r = fs::read_to_string(slow.join("related_cpus")).unwrap_or_default();
        r.split_whitespace().count().max(1)
    } else {
        total.div_ceil(2)
    };
    let mut fr: Vec<u32> = fs::read_to_string(slow.join("scaling_available_frequencies")).unwrap_or_default().split_whitespace().filter_map(|v| v.parse().ok()).collect();
    fr.sort();
    let khz = match fr.last() {
        Some(&mx) => {
            let lim = (mx as u64 * 67 / 100) as u32;
            fr.iter().copied().filter(|f| *f <= lim).max().unwrap_or(fr[0])
        }
        None => 787_200,
    };
    (on, total, khz)
}

/// Battery Saver in words for this phone: "2 of 4 cores, up to 787 MHz"
pub fn saver_words() -> String {
    let (on, total, khz) = saver_plan();
    let speed = if khz >= 1_000_000 { format!("{:.2} GHz", khz as f32 / 1_000_000.0) } else { format!("{} MHz", khz / 1000) };
    crate::i18n::tr("%1 of %2 cores, up to %3").replace("%1", &on.to_string()).replace("%2", &total.to_string()).replace("%3", &speed)
}

// ---------- Audio ----------

/// Volume ALSA 0..1 (la shell gira fuori dalla sessione utente, niente PipeWire)
pub fn volume() -> Option<f32> {
    let names = scontrol_names()?;
    let ctl = pick_control(&names)?;
    if ctl.starts_with("RX4 Digital") || ctl.starts_with("RX3 Digital") {
        // Codec digital gain (WCD9306/9302 or SM-T295): read in dB from RX1.
        // The Lumia speaker sums both channels and sits lower; SM-T295 uses
        // 0 dB (value 84) as its top for RX1/RX2/RX3.
        let top = if is_sm_t295_audio(&names) { 0 } else { HP_TOP_DB };
        let out = Command::new("amixer").args(["get", "RX1 Digital"]).output().ok()?;
        return parse_db(&String::from_utf8_lossy(&out.stdout)).map(|db| db_to_level(db - top as f32));
    }
    let out = Command::new("amixer").args(["-M", "get", &ctl]).output().ok()?;
    parse_volume(&String::from_utf8_lossy(&out.stdout))
}

/// Simple mixer control names reported by amixer for the default card
fn scontrol_names() -> Option<Vec<String>> {
    let out = Command::new("amixer").arg("scontrols").output().ok()?;
    let names: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once('\'').map(|(_, r)| r.rsplit_once('\'').map(|(n, _)| n.to_string()).unwrap_or_default()))
        .filter(|n| !n.is_empty())
        .collect();
    if names.is_empty() { None } else { Some(names) }
}

/// SM-T295 (SDM429 + dual AW87319 speaker amps) exposes "Speaker Amp Left
/// Mode" and "Speaker Switch"; the Lumia WCD9306/9302 codecs do not.
pub fn is_sm_t295_audio(names: &[String]) -> bool {
    names.iter().any(|n| n == "Speaker Amp Left Mode") && names.iter().any(|n| n == "Speaker Switch")
}

/// SM-T295 audio card id from /proc/asound/cards (" 0 [samsunggtowifi ]: ...")
fn sm_t295_card() -> Option<String> {
    let cards = fs::read_to_string("/proc/asound/cards").ok()?;
    for l in cards.lines() {
        if l.contains("samsung-gtowifi") || l.contains("samsunggtowifi") {
            if let Some((_, r)) = l.split_once('[') {
                if let Some((id, _)) = r.split_once(']') {
                    let id = id.trim();
                    if !id.is_empty() {
                        return Some(id.to_string());
                    }
                }
            }
        }
    }
    None
}

/// True when headphones are plugged into the SM-T295 3.5 mm jack. Mainline
/// exposes it as the "samsung-gtowifi Headset Jack" input device with EV_SW
/// bits (SW_HEADPHONE_INSERT = bit 2); there is no ALSA jack kcontrol and no
/// /sys/class/switch entry. EVIOCGSW reads the current switch state.
#[cfg(all(unix, feature = "native"))]
pub fn headphone_plugged() -> bool {
    use std::os::unix::io::AsRawFd;
    let Ok(dir) = fs::read_dir("/dev/input") else { return false };
    for e in dir.flatten() {
        let fname = e.file_name();
        let Some(fname) = fname.to_str() else { continue };
        if !fname.starts_with("event") {
            continue;
        }
        let Ok(f) = fs::File::open(e.path()) else { continue };
        let fd = f.as_raw_fd();
        let mut name = [0u8; 256];
        // EVIOCGNAME(256) = _IOC(_IOC_READ, 'E', 0x06, 256)
        let n = unsafe { libc::ioctl(fd, 0x8100_4506u32 as _, name.as_mut_ptr()) };
        if n <= 0 {
            continue;
        }
        let dev = String::from_utf8_lossy(&name[..(n as usize).min(name.len()).saturating_sub(1)]).to_string();
        if !dev.contains("Headset") {
            continue;
        }
        let mut sw: libc::c_ulong = 0;
        // EVIOCGSW(sizeof(unsigned long)) = _IOC(_IOC_READ, 'E', 0x18, size)
        let sz = std::mem::size_of::<libc::c_ulong>() as u64;
        let req = (2u64 << 30) | (sz << 16) | ((b'E' as u64) << 8) | 0x18;
        if unsafe { libc::ioctl(fd, req as _, &mut sw) } == 0 {
            return (sw & (1 << 2)) != 0;
        }
    }
    false
}

#[cfg(not(all(unix, feature = "native")))]
pub fn headphone_plugged() -> bool {
    false
}

/// Last jack state the SM-T295 playback route was set for: 2 = not set yet.
static SM_T295_JACK: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);

/// Route the SM-T295 codec for the current output. The mainline card
/// (samsunggtowifi: MSM8916 WCD + dual AW87319) has no UCM profile that raw
/// ALSA apps apply, so mpv/aplay/GStreamer left `RX3 MIX1 INP1` at ZERO and
/// `SPK DAC Switch` off: the speaker was completely silent. Speaker: RX3 fed
/// by RX1/RX2, SPK DAC on, amp mode Speaker, Speaker Switch on. Headphones:
/// RX1/RX2 -> RDAC2/HPHL/HPHR, SPK DAC off, RX3 inputs ZERO. Digital volumes
/// (0 dB = 84 top on RX1/RX2/RX3) are set separately by set_volume().
fn sm_t295_apply(jack: bool) {
    let Some(card) = sm_t295_card() else { return };
    let mut script = String::from(
        "cset name='PRI_MI2S_RX Audio Mixer MultiMedia1' 1\n\
         cset name='RX1 MIX1 INP1' RX1\n\
         cset name='RX2 MIX1 INP1' RX2\n\
         cset name='RDAC2 MUX' RX2\n\
         cset name='HPHL' Switch\n\
         cset name='HPHR' Switch\n",
    );
    if jack {
        script.push_str(
            "cset name='SPK DAC Switch' off\n\
             cset name='RX3 MIX1 INP1' ZERO\n\
             cset name='RX3 MIX1 INP2' ZERO\n\
             cset name='Speaker Switch' off\n\
             cset name='Headphones Switch' on\n",
        );
    } else {
        script.push_str(
            "cset name='RX3 MIX1 INP1' RX1\n\
             cset name='RX3 MIX1 INP2' RX2\n\
             cset name='SPK DAC Switch' on\n\
             cset name='Speaker Amp Left Mode' Speaker\n\
             cset name='Speaker Amp Right Mode' Speaker\n\
             cset name='Headphones Switch' off\n\
             cset name='Speaker Switch' on\n",
        );
    }
    if let Ok(mut child) = Command::new("amixer")
        .args(["-q", "-c", &card, "-s"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        use std::io::Write;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(script.as_bytes());
        }
        let _ = child.wait();
    }
}

/// Apply the SM-T295 playback route (no-op on other codecs). `force` re-applies
/// it even if the jack state did not change (after a call or a BT handoff).
pub fn sm_t295_route(force: bool) {
    let Some(names) = scontrol_names() else { return };
    if !is_sm_t295_audio(&names) {
        return;
    }
    let jack = headphone_plugged();
    let cur = if jack { 1u8 } else { 0u8 };
    if !force && SM_T295_JACK.load(std::sync::atomic::Ordering::Relaxed) == cur {
        return;
    }
    SM_T295_JACK.store(cur, std::sync::atomic::Ordering::Relaxed);
    sm_t295_apply(jack);
}

/// Cheap once-a-second check from the shell clock: follows the headphone jack.
pub fn sm_t295_jack_tick() {
    let jack = headphone_plugged();
    let cur = if jack { 1u8 } else { 0u8 };
    if SM_T295_JACK.load(std::sync::atomic::Ordering::Relaxed) != cur {
        sm_t295_route(true);
    }
}

pub fn pick_control(names: &[String]) -> Option<String> {
    // The Lumia codec card has no Master: its speaker path ends in RX4
    // (WCD9306) or RX3 (WCD9302, the Lumia 735)
    for want in ["Master", "A2DP", "RX4 Digital", "RX3 Digital", "Speaker", "PCM"] {
        // the codec names are exact: "Digital RX3 Digital" (PM660L) is not
        // the Lumia's "RX3 Digital" and does not drive a speaker there
        if let Some(n) = names.iter().find(|n| if want.starts_with("RX") { n.starts_with(want) } else { n.contains(want) }) {
            return Some(n.clone());
        }
    }
    names.first().cloned()
}

pub fn parse_volume(s: &str) -> Option<f32> {
    let start = s.find('[')?;
    let end = s[start..].find("%]")? + start;
    s[start + 1..end].parse::<f32>().ok().map(|v| v / 100.0)
}

/// "[-20.00dB]" in amixer output
pub fn parse_db(s: &str) -> Option<f32> {
    let end = s.find("dB]")?;
    let start = s[..end].rfind('[')?;
    s[start + 1..end].parse::<f32>().ok()
}

/// Slider 0..1 to codec gain: 0 is muted, then -40..0 dB, never above 0 dB so
/// the digital path cannot clip
pub fn level_to_db(v: f32) -> i32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.001 { -84 } else { (-40.0 + v * 40.0).round() as i32 }
}

pub fn db_to_level(db: f32) -> f32 {
    if db <= -80.0 { 0.0 } else { ((db + 40.0) / 40.0).clamp(0.0, 1.0) }
}

/// The top of the slider on the codec: below 0 dB, because the speaker and
/// the headphone amplifiers distorted at full level (music crackled, 05/12).
/// The speaker sums both channels, so it sits lower again
const HP_TOP_DB: i32 = -4;
const SPK_TOP_DB: i32 = -12;

pub fn set_volume(v: f32) {
    let Some(names) = scontrol_names() else { return };
    let Some(ctl) = pick_control(&names) else { return };
    if ctl.starts_with("RX4 Digital") || ctl.starts_with("RX3 Digital") {
        // Speaker (RX4 on the WCD9306, RX3 on the WCD9302) and headphones or
        // earpiece (RX1, RX2) together, so the level does not jump when the
        // output changes. On the Lumia the speaker sums both channels and
        // runs 6 dB lower; SM-T295 keeps 0 dB (84) on all three paths.
        let (hp_top, spk_top) = if is_sm_t295_audio(&names) { (0, 0) } else { (HP_TOP_DB, SPK_TOP_DB) };
        let raw = level_to_db(v);
        let d = if raw <= -84 { -84 } else { raw + hp_top };
        let spk = if raw <= -84 { -84 } else { raw + spk_top };
        let spk_ctl = if ctl.starts_with("RX4") { "RX4 Digital" } else { "RX3 Digital" };
        // "--": a level like -16dB was read as options and amixer refused
        // every change (the volume never moved on the codec, 05/12)
        run("amixer", &["-q", "--", "set", spk_ctl, &format!("{spk}dB")]);
        for c in ["RX1 Digital", "RX2 Digital"] {
            run("amixer", &["-q", "--", "set", c, &format!("{d}dB")]);
        }
        return;
    }
    run("amixer", &["-q", "-M", "set", &ctl, &format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round())]);
}

// ---------- Bluetooth ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BtDev {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
}

fn btctl(args: &[&str]) -> String {
    // through the helper (root): as the user, scan and pair were refused by
    // BlueZ and the device list stayed empty
    let mut full = vec!["-n", "/usr/libexec/cheip/cheip-helper", "btctl"];
    full.extend_from_slice(args);
    let out = Command::new("doas").args(&full).output();
    match out {
        Ok(o) if o.status.success() || !o.stdout.is_empty() => String::from_utf8_lossy(&o.stdout).to_string(),
        _ => Command::new("bluetoothctl").args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default(),
    }
}

/// "Device AA:BB:.. Name" lines of bluetoothctl
pub fn parse_bt_devices(s: &str) -> Vec<(String, String)> {
    s.lines()
        .filter_map(|l| l.trim().strip_prefix("Device "))
        .filter_map(|r| r.split_once(' ').map(|(m, n)| (m.to_string(), n.trim().to_string())))
        .filter(|(m, _)| m.len() == 17)
        .collect()
}

/// Every known device: paired ones first, then the ones found by a scan.
/// Devices with no real name (only their address) are left out
pub fn bt_devices() -> Vec<BtDev> {
    let paired: Vec<String> = parse_bt_devices(&btctl(&["devices", "Paired"])).into_iter().map(|d| d.0).collect();
    let connected: Vec<String> = parse_bt_devices(&btctl(&["devices", "Connected"])).into_iter().map(|d| d.0).collect();
    let mut v: Vec<BtDev> = parse_bt_devices(&btctl(&["devices"]))
        .into_iter()
        .filter(|(m, n)| paired.contains(m) || n.replace('-', ":") != *m)
        .map(|(mac, name)| BtDev { paired: paired.contains(&mac), connected: connected.contains(&mac), mac, name })
        .collect();
    v.sort_by_key(|d| (!d.connected, !d.paired, d.name.to_lowercase()));
    v
}

pub fn bt_scan(secs: u32) {
    let _ = btctl(&["power", "on"]);
    let _ = btctl(&["pairable", "on"]);
    let _ = btctl(&["discoverable", "on"]);
    let t = secs.to_string();
    let _ = btctl(&["--timeout", &t, "scan", "on"]);
}

/// Pair (no PIN, like headphones and speakers), trust and connect
pub fn bt_pair(mac: &str) -> Result<(), String> {
    let _ = btctl(&["power", "on"]);
    let _ = btctl(&["pairable", "on"]);
    let out = btctl(&["--agent", "NoInputNoOutput", "--timeout", "25", "pair", mac]);
    if !out.contains("Pairing successful") && !out.contains("AlreadyExists") && !btctl(&["info", mac]).contains("Paired: yes") {
        return Err("Pairing failed: put the device in pairing mode".into());
    }
    let _ = btctl(&["trust", mac]);
    if bt_connect(mac).is_ok() {
        return Ok(());
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    bt_connect(mac)
}

pub fn bt_connect(mac: &str) -> Result<(), String> {
    let out = btctl(&["--timeout", "20", "connect", mac]);
    if out.contains("Connection successful") || btctl(&["info", mac]).contains("Connected: yes") {
        audio_route();
        Ok(())
    } else {
        Err("Could not connect".into())
    }
}

pub fn bt_disconnect(mac: &str) {
    let _ = btctl(&["disconnect", mac]);
    audio_route();
}

pub fn bt_forget(mac: &str) {
    let _ = btctl(&["remove", mac]);
    audio_route();
}

/// The connected Bluetooth device that plays audio (A2DP sink), if any
pub fn bt_audio_sink() -> Option<String> {
    parse_bt_devices(&btctl(&["devices", "Connected"]))
        .into_iter()
        .map(|d| d.0)
        .find(|m| btctl(&["info", m]).contains("Audio Sink"))
}

pub const ASOUND_CONF: &str = "/etc/asound.conf";

/// First line of /etc/asound.conf for a target: the file itself is written
/// by the helper (the shell is a normal user), this line says which one is
/// there. `bt`: the Bluetooth headphones, else the phone's own sound card
pub fn asound_mark(bt: Option<&str>) -> String {
    match bt {
        Some(mac) => format!("# Cheip OS: sound goes to Bluetooth {mac}"),
        None => "# Cheip OS: sound goes to the phone, v2".into(),
    }
}

/// ALSA "default" for every app: the Bluetooth headphones when connected
/// (bluealsa), otherwise the sound card
pub fn audio_route() {
    let bt = bt_audio_sink();
    let want = asound_mark(bt.as_deref());
    let have = fs::read_to_string(ASOUND_CONF).ok().and_then(|t| t.lines().next().map(str::to_string));
    if have.as_deref() != Some(want.as_str()) {
        helper(&["audio-route", bt.as_deref().unwrap_or("phone")]);
    }
    if bt.is_none() {
        sm_t295_route(false);
    } else {
        // Bluetooth owns the ALSA default: re-apply the codec route when it goes away
        SM_T295_JACK.store(2, std::sync::atomic::Ordering::Relaxed);
    }
}

pub fn bt_paired() -> Vec<String> {
    Command::new("bluetoothctl")
        .args(["devices", "Paired"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.strip_prefix("Device ").and_then(|r| r.split_once(' ')).map(|(_, n)| n.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// The country of the clock's time zone (ISO 3166 code, like IT or US):
/// radio and podcasts from there. zone1970.tab can list several countries per
/// zone, zone.tab one: read zone.tab first
pub fn country_code() -> String {
    let tz = timezone();
    for f in ["/usr/share/zoneinfo/zone.tab", "/usr/share/zoneinfo/zone1970.tab"] {
        if let Ok(t) = fs::read_to_string(f) {
            if let Some(code) = country_of(&t, &tz) {
                return code;
            }
        }
    }
    "US".into()
}

pub fn country_of(table: &str, tz: &str) -> Option<String> {
    table
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .find(|c| c.len() >= 3 && c[2] == tz)
        .map(|c| c[0].split(',').next().unwrap_or("US").to_string())
}

pub fn timezone() -> String {
    fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| p.to_str().and_then(|s| s.split("zoneinfo/").nth(1)).map(|s| s.to_string()))
        .unwrap_or_else(|| "Europe/Rome".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn tablet_words() {
        TABLET.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(dev_text("About phone"), "About tablet");
        assert_eq!(dev_text("restart the phone"), "restart the tablet");
        assert_eq!(dev_text("Restart into Windows Phone"), "Restart into Windows Phone");
        assert_eq!(dev_text("headphones and a phone number"), "headphones and a phone number");
        assert_eq!(dev_text("This phone has a 32-bit processor"), "This tablet has a 32-bit processor");
        TABLET.store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(dev_text("About phone"), "About phone");
    }

    use super::*;

    #[test]
    fn tz_country() {
        let t = "# comment\nIT\t+4154+01229\tEurope/Rome\nGB\t+513030-0000731\tEurope/London\n";
        assert_eq!(country_of(t, "Europe/Rome").as_deref(), Some("IT"));
        assert_eq!(country_of(t, "Europe/London").as_deref(), Some("GB"));
        assert_eq!(country_of(t, "Asia/Tokyo"), None);
    }

    #[test]
    fn bt_parse() {
        let v = parse_bt_devices("Device 11:22:33:44:55:66 JBL Flip 4\nDevice AA:BB:CC:DD:EE:FF AA-BB-CC-DD-EE-FF\nnoise\n");
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], ("11:22:33:44:55:66".into(), "JBL Flip 4".into()));
        assert!(asound_mark(Some("11:22:33:44:55:66")).ends_with("11:22:33:44:55:66"));
        assert!(!asound_mark(None).contains("Bluetooth"));
        assert_eq!(pick_control(&["Mic".into(), "JBL A2DP".into()]).as_deref(), Some("JBL A2DP"));
        assert_eq!(pick_control(&["ADC1".into(), "RX1 Digital".into(), "RX4 Digital".into()]).as_deref(), Some("RX4 Digital"));
        assert_eq!(parse_db("Mono: 104 [-20.00dB]"), Some(-20.0));
        assert_eq!(level_to_db(0.0), -84);
        assert_eq!(level_to_db(1.0), 0);
        assert!((db_to_level(-20.0) - 0.5).abs() < 0.01);
    }

    #[test]
    fn nokia_soc_table() {
        assert_eq!(soc_from_ocv(3000), 0);
        assert_eq!(soc_from_ocv(3831), 50);
        assert_eq!(soc_from_ocv(4191), 90);
        assert_eq!(soc_from_ocv(4317), 100);
        assert_eq!(soc_from_ocv(4400), 100);
        assert!((soc_from_ocv(4000) - 72).abs() <= 1);
    }

    #[test]
    fn wifi_parse() {
        let s = "*:Casa Casale:82:WPA2\n :Casa Casale:40:WPA2\n :Bar\\:Centro:55:\n :FASTWEB-12:61:WPA1 WPA2\n ::30:WPA2\n";
        let v = parse_wifi(s);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], WifiNet { ssid: "Casa Casale".into(), signal: 82, secure: true, active: true });
        assert_eq!(v[2].ssid, "Bar:Centro");
        assert!(!v[2].secure);
    }

    #[test]
    fn volume_parse() {
        let s = "Simple mixer control 'Master',0\n  Mono: Playback 42 [65%] [on]";
        assert_eq!(parse_volume(s), Some(0.65));
    }
}

/// Installa un APK in Waydroid. Se la sessione Android è spenta la avvia e aspetta
/// che sia pronta (al primo avvio Waydroid scarica l'immagine Android).
pub fn install_apk(path: &Path) -> Result<(), String> {
    if !waydroid_installed() {
        return Err("The Android layer (Waydroid) is not installed on this build.".into());
    }
    #[cfg(feature = "native")]
    {
        if !crate::ctl_wl::android_ready() {
            return Err("Android is not set up yet: Settings > Android apps > Set up.".into());
        }
        // container and session, the session drawing in the shell's compositor
        crate::ctl_wl::ensure_android();
        // booted, not only running: an install sent while Android was
        // still starting was lost (04/12, Aurora from Files)
        let mut ready = false;
        for _ in 0..210 {
            if waydroid_running() && android_booted() {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        if !ready {
            return Err("Android didn't start in time. Open Settings > Android apps and try again.".into());
        }
    }
    // Prefer direct cheip-helper install (handles unfreeze + `-g` auto-permissions + .xapk/.apks
    // split bundles cleanly without relying on waydroidplatform binder timeouts), falling back
    // to `waydroid app install` for paths outside ~/Downloads and ~/.cache.
    let path_str = path.to_string_lossy().to_string();
    let helper_ok = helper(&["android", "install", &path_str]);
    let ok = if helper_ok {
        true
    } else {
        let out = Command::new("waydroid").args(["app", "install"]).arg(path).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            true
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() { "Installation failed.".into() } else { err });
        }
    };
    if ok {
        // its home icon: the .desktop file Waydroid writes a moment later; create a fallback
        // entry if direct pm install succeeded without waydroidplatform generating one.
        if let (Some(home), Ok(info)) = (std::env::var_os("HOME"), crate::apk::read(path)) {
            let pkg = info.package;
            let apps_dir = Path::new(&home).join(".local/share/applications");
            let f = apps_dir.join(format!("waydroid.{pkg}.desktop"));
            for _ in 0..10 {
                if f.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            if !f.exists() && !pkg.is_empty() {
                let _ = fs::create_dir_all(&apps_dir);
                let label = if info.label.is_empty() { pkg.clone() } else { info.label };
                let entry = format!(
                    "[Desktop Entry]\nType=Application\nName={label}\nExec=waydroid app launch {pkg}\nCategories=X-WayDroid-App;\nX-Purism-FormFactor=Workstation;Mobile;\n"
                );
                let _ = fs::write(&f, entry);
            }
        }
        Ok(())
    } else {
        Err("Installation failed.".into())
    }
}
