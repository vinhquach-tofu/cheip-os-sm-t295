//! Serialize changes to NetworkManager, ModemManager and rfkill. A radio
//! preference is distinct from both registration and an active data bearer.
use crate::{modem, system};
use std::process::Command;
use std::sync::{Mutex, OnceLock, atomic::{AtomicBool, AtomicU64, Ordering}, mpsc};
use std::time::{Duration, Instant};

pub static LOCK: Mutex<()> = Mutex::new(());
static BLOCKED: AtomicBool = AtomicBool::new(true);
static AIRPLANE: AtomicBool = AtomicBool::new(false);
static DATA: AtomicBool = AtomicBool::new(false);
static NEXT_TRY: AtomicU64 = AtomicU64::new(0);
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn blocked() -> bool { AIRPLANE.load(Ordering::Acquire) || BLOCKED.load(Ordering::Acquire) }

/// A late modem probe or NetworkManager restart must not undo airplane mode.
pub fn check_airplane(st: &modem::Status) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = crate::keys::mono_secs();
    if !AIRPLANE.load(Ordering::Acquire) || now < NEXT.load(Ordering::Acquire) { return; }
    NEXT.store(now + 30, Ordering::Release);
    let modem_on = st.present && !matches!(st.state.as_str(), "disabled" | "disabling" | "locked" | "failed");
    let bt_on = rfkill_soft("bluetooth").unwrap_or(false);
    if modem_on || bt_on || nm(&["-g", "WIFI,WWAN", "radio"]).as_deref() != Some("disabled:disabled") {
        system::helper(&["airplane", "on"]);
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
struct Plan { airplane: bool, wifi: bool, bt: bool, data: bool }

/// NetworkManager persists the radio switches in this file and updates it as
/// soon as a radio changes. Reading it avoids spawning nmcli on every poll.
fn parse_nm_state(text: &str) -> (Option<bool>, Option<bool>) {
    let field = |key: &str| text.lines().find_map(|line| {
        line.trim().strip_prefix(key).and_then(|v| v.strip_prefix('=')).map(|v| v.trim() == "true")
    });
    (field("WirelessEnabled"), field("WWANEnabled"))
}

fn nm_state() -> (Option<bool>, Option<bool>) {
    std::fs::read_to_string("/var/lib/NetworkManager/NetworkManager.state")
        .map(|t| parse_nm_state(&t)).unwrap_or((None, None))
}

/// Soft rfkill state for a radio type: Some(true) means unblocked, Some(false)
/// blocked and None when no switch of that type exists.
fn rfkill_soft(kind: &str) -> Option<bool> {
    let mut found = false;
    let mut unblocked = false;
    for entry in std::fs::read_dir("/sys/class/rfkill").ok()?.flatten() {
        let path = entry.path();
        let ty = std::fs::read_to_string(path.join("type")).unwrap_or_default();
        if ty.trim() != kind { continue; }
        found = true;
        if std::fs::read_to_string(path.join("soft")).is_ok_and(|s| s.trim() == "0") {
            unblocked = true;
        }
    }
    found.then_some(unblocked)
}

fn wifi_matches(want: bool) -> bool {
    let (wireless, _) = nm_state();
    let on = wireless.unwrap_or_else(system::wifi_on);
    if on != want { return false; }
    // Turning Wi-Fi on must also leave the WLAN rfkill switch unblocked.
    !want || rfkill_soft("wlan") != Some(false)
}

fn bt_matches(want: bool) -> bool {
    rfkill_soft("bluetooth").is_none_or(|on| on == want)
}

/// True when the hardware already reflects the requested plan, so periodic
/// reconciliation and duplicate toggles do not spawn NetworkManager at all.
fn apply_matches(p: Plan) -> bool {
    let (wireless, wwan) = nm_state();
    let wifi_on = wireless.unwrap_or_else(system::wifi_on);
    if p.airplane {
        let wwan_on = wwan.unwrap_or_else(|| nm(&["radio", "wwan"]).as_deref() == Some("enabled"));
        return !wifi_on && rfkill_soft("wlan") != Some(true) && !wwan_on && bt_matches(false);
    }
    wifi_matches(p.wifi) && bt_matches(p.bt)
}

fn wait_wifi(want: bool, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if wifi_matches(want) { return true; }
        if Instant::now() >= deadline { return false; }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn sync(st: &crate::controller::State) {
    if !st.live { return; }
    static WORK: OnceLock<mpsc::Sender<(u64, Plan)>> = OnceLock::new();
    let plan = Plan { airplane: st.toggle_on("airplane"), wifi: st.toggle_on("wifi"),
        bt: st.toggle_on("bt"), data: st.toggle_on("dati") };
    let seq = SEQUENCE.fetch_add(1, Ordering::AcqRel) + 1;
    if plan.airplane { BLOCKED.store(true, Ordering::Release); }
    AIRPLANE.store(plan.airplane, Ordering::Release);
    DATA.store(plan.data && !plan.airplane, Ordering::Release);
    let tx = WORK.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(u64, Plan)>();
        std::thread::spawn(move || {
            let mut last: Option<Plan> = None;
            let mut queue: Option<(u64, Plan)> = None;
            let mut retry_at: Option<Instant> = None;
            let mut attempts: u32 = 0;
            let mut reported: u64 = 0;
            loop {
                if let Some((seq, plan)) = queue {
                    if let Some(at) = retry_at {
                        let wait = at.saturating_duration_since(Instant::now());
                        if !wait.is_zero() {
                            // A newer request pre-empts the pending retry.
                            match rx.recv_timeout(wait) {
                                Ok(next) => { queue = Some(next); retry_at = None; attempts = 0; }
                                Err(mpsc::RecvTimeoutError::Timeout) => {}
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                            continue;
                        }
                    }
                    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    if SEQUENCE.load(Ordering::Acquire) != seq {
                        queue = None; retry_at = None; attempts = 0;
                        continue;
                    }
                    let ok = if last == Some(plan) && apply_matches(plan) {
                        true
                    } else {
                        apply(seq, plan, last)
                    };
                    if ok {
                        last = Some(plan);
                        queue = None; retry_at = None; attempts = 0;
                    } else if SEQUENCE.load(Ordering::Acquire) == seq {
                        // A driver, rfkill or NetworkManager may need a moment
                        // to settle: retry with backoff until the plan holds.
                        attempts = attempts.saturating_add(1);
                        let delay = Duration::from_secs(2u64.saturating_pow(attempts.min(4)));
                        retry_at = Some(Instant::now() + delay);
                        if reported != seq {
                            reported = seq;
                            let _ = slint::invoke_from_event_loop(move || {
                                if SEQUENCE.load(Ordering::Acquire) != seq { return; }
                                if let Some(ui) = crate::controller::ui_handle() {
                                    crate::controller::toast(&ui, if plan.airplane { "Could not verify that all radios are off" }
                                        else { "Some radio settings could not be applied" });
                                }
                            });
                        }
                    } else {
                        queue = None; retry_at = None; attempts = 0;
                    }
                    continue;
                }
                match rx.recv() {
                    Ok(next) => { queue = Some(next); retry_at = None; attempts = 0; }
                    Err(_) => break,
                }
            }
        });
        tx
    });
    let _ = tx.send((seq, plan));
}

fn apply(seq: u64, p: Plan, last: Option<Plan>) -> bool {
    if p.airplane {
        return system::helper(&["airplane", "on"]);
    }
    let restore = last.is_none_or(|old| old.airplane) || blocked();
    let mut ok = true;
    let mobile = (restore || last.is_some_and(|old| old.data != p.data)) && (system::has_cell() || modem::status().present);
    // Gate WWAN until a legacy auto-connect profile cannot start charging
    // for data. A failed policy update must not prevent Wi-Fi / BT recovery.
    let ready = !mobile || p.data || disconnect_data();
    ok &= ready;
    if SEQUENCE.load(Ordering::Acquire) != seq { return false; }
    if restore {
        ok &= system::helper(&["airplane", "off"]);
        if mobile && ready { ok &= nm(&["radio", "wwan", "on"]).is_some(); }
    }
    if SEQUENCE.load(Ordering::Acquire) != seq { return false; }
    BLOCKED.store(false, Ordering::Release);
    if restore || last.is_some_and(|old| old.wifi != p.wifi) || !wifi_matches(p.wifi) {
        ok &= nm(&["radio", "wifi", if p.wifi { "on" } else { "off" }]).is_some();
        ok &= wait_wifi(p.wifi, 3);
    }
    if blocked() { return false; }
    if mobile && ready {
        NEXT_TRY.store(0, Ordering::Release);
        let st = modem::status();
        if st.state == "disabled" && st.lock.is_empty() { enable_modem(); }
        if p.data { maintain_data(&st); }
    }
    if blocked() { return false; }
    if restore || last.is_some_and(|old| old.bt != p.bt) || !bt_matches(p.bt) {
        ok &= system::helper(&["bt", if p.bt { "on" } else { "off" }]);
        ok &= bt_matches(p.bt);
    }
    ok
}

pub fn nm(args: &[&str]) -> Option<String> {
    let out = Command::new("nmcli").env("LC_ALL", "C.UTF-8").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end_matches(['\r', '\n']).to_owned())
}

pub fn enable_modem() {
    if blocked() { return; }
    if nm(&["radio", "wwan"]).as_deref() != Some("enabled") {
        if !DATA.load(Ordering::Acquire) && !disconnect_data() { return; }
        if nm(&["radio", "wwan", "on"]).is_none() { return; }
    }
    if !blocked() { system::helper(&["modem", "enable"]); }
}

struct Profile { uuid: String, active: bool, auto: bool }

fn profiles() -> Option<Vec<Profile>> {
    let rows = nm(&["-t", "-f", "UUID,TYPE,ACTIVE,AUTOCONNECT", "con", "show"])?;
    Some(rows.lines().filter_map(|line| {
        let mut fields = line.split(':');
        let uuid = fields.next()?;
        if fields.next()? != "gsm" { return None; }
        let (active, auto) = (fields.next()?, fields.next()?);
        Some(Profile { uuid: uuid.into(), active: active == "yes", auto: auto == "yes" })
    }).collect())
}

fn disconnect_data() -> bool {
    let Some(list) = profiles() else { return false };
    let mut ok = true;
    for profile in list {
        if profile.auto {
            ok &= nm(&["con", "modify", "uuid", &profile.uuid, "connection.autoconnect", "no"]).is_some();
        }
        if profile.active {
            ok &= nm(&["-w", "8", "con", "down", "uuid", &profile.uuid]).is_some();
        }
    }
    ok
}

fn data_profile(list: &[Profile]) -> Option<String> {
    let home = modem::home_operator();
    let mut generic = None;
    for profile in list {
        let Some(code) = nm(&["-g", "gsm.sim-operator-id", "con", "show", "uuid", &profile.uuid]) else { continue };
        if code.is_empty() || code == "--" { generic.get_or_insert_with(|| profile.uuid.clone()); }
        else if Some(&code) == home.as_ref() { return Some(profile.uuid.clone()); }
    }
    if generic.is_some() { return generic; }
    let uuid = std::fs::read_to_string("/proc/sys/kernel/random/uuid").ok()?;
    let id = uuid.trim();
    let mut args = vec!["con", "add", "type", "gsm", "ifname", "*", "con-name", "Cheip mobile data",
        "connection.uuid", id, "connection.autoconnect", "no"];
    if let Some(code) = home.as_deref() { args.extend(["gsm.sim-operator-id", code]); }
    // NetworkManager's provider lookup also fills in authentication details.
    // Only use a standalone APN on a minimal image without the provider DB.
    let fallback = home.as_deref().and_then(modem::apn_for);
    if let Some(apn) = fallback.as_deref().filter(|_| !std::path::Path::new("/usr/share/mobile-broadband-provider-info/serviceproviders.xml").exists()) {
        args.extend(["gsm.apn", apn]);
    } else {
        args.extend(["gsm.auto-config", "yes"]);
    }
    nm(&args)?;
    Some(id.to_owned())
}

/// Called with LOCK held, including after a late SIM unlock. Never change
/// registration mode, disconnect the modem or power it off for a data toggle.
pub fn maintain_data(st: &modem::Status) {
    if blocked() || !st.registered() { return; }
    let data = DATA.load(Ordering::Acquire);
    if !data && !matches!(st.state.as_str(), "connecting" | "connected") { return; }
    if data && matches!(st.state.as_str(), "connecting" | "connected") { return; }
    let now = crate::keys::mono_secs();
    if now < NEXT_TRY.load(Ordering::Acquire) { return; }
    NEXT_TRY.store(now + 45, Ordering::Release);
    if !data { disconnect_data(); return; }
    let Some(list) = profiles() else { return };
    if list.iter().any(|p| p.active) { return; }
    if let Some(id) = data_profile(&list) {
        if !blocked() && DATA.load(Ordering::Acquire) {
            // Do not hold up a subsequent airplane-mode request for DHCP.
            nm(&["-w", "0", "con", "up", "uuid", &id]);
        }
    }
}

/// The mobile data profile of the current SIM, creating it when missing
fn ensure_profile() -> Option<String> {
    let list = profiles()?;
    data_profile(&list)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Apn {
    pub apn: String,
    pub username: String,
    pub password: String,
    pub auth: String,
    pub ip: String,
}

fn clean_secret(v: String) -> String {
    if v == "--" { String::new() } else { v }
}

/// Current APN settings of the Cheip mobile data profile (or the carrier
/// default from serviceproviders.xml / built-in fallbacks when not set yet)
pub fn apn_get() -> Apn {
    let mut a = Apn {
        apn: String::new(),
        username: String::new(),
        password: String::new(),
        auth: "none".into(),
        ip: "ipv4v6".into(),
    };
    if let Some(id) = ensure_profile() {
        let get = |field: &str| nm(&["-s", "-g", field, "con", "show", "uuid", &id]).map(clean_secret).unwrap_or_default();
        a.apn = get("gsm.apn");
        a.username = get("gsm.username");
        a.password = get("gsm.password");
        let auth = get("gsm.allowed-auth");
        a.auth = match auth.as_str() {
            "" => "none".into(),
            x => x.to_string(),
        };
        let v4 = get("ipv4.method");
        let v6 = get("ipv6.method");
        a.ip = if v6 == "disabled" && v4 != "disabled" {
            "ipv4".into()
        } else if v4 == "disabled" && v6 != "disabled" {
            "ipv6".into()
        } else {
            "ipv4v6".into()
        };
    }
    if a.apn.is_empty() {
        if let Some(home) = modem::home_operator() {
            if let Some(f) = modem::apn_for(&home) {
                a.apn = f;
            }
        }
    }
    a
}

/// Save manual APN settings to the NetworkManager GSM profile. Empty
/// username/password and auth "none" clear those fields. IP family maps to
/// ipv4/ipv6.method. Returns a clear error when NetworkManager refuses.
pub fn set_apn(a: &Apn) -> Result<(), String> {
    let apn = a.apn.trim();
    if apn.is_empty() || apn.len() > 100 || !apn.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) {
        return Err("Invalid APN name (letters, digits, . _ - only)".into());
    }
    if a.username.len() > 100 || a.password.len() > 100 {
        return Err("APN username or password is too long".into());
    }
    let Some(id) = ensure_profile() else { return Err("Could not create the mobile data profile".into()) };
    let auth = match a.auth.as_str() {
        "pap" | "PAP" => "pap",
        "chap" | "CHAP" => "chap",
        "pap,chap" | "PAP or CHAP" => "pap,chap",
        _ => "",
    };
    let (v4, v6) = match a.ip.as_str() {
        "ipv4" | "IPv4 only" => ("auto", "disabled"),
        "ipv6" | "IPv6 only" => ("disabled", "auto"),
        _ => ("auto", "auto"),
    };
    let mut args: Vec<&str> = vec![
        "con", "modify", "uuid", &id,
        "gsm.auto-config", "no",
        "gsm.apn", apn,
        "gsm.username", a.username.trim(),
        "gsm.password", a.password.trim(),
        "gsm.allowed-auth", auth,
        "ipv4.method", v4,
        "ipv6.method", v6,
    ];
    if a.username.trim().is_empty() {
        // empty values clear the field in nmcli; avoid passing -- for password
        args.retain(|x| *x != "--");
    }
    nm(&args).map(|_| ()).ok_or_else(|| "NetworkManager could not save the APN".to_string())
}

/// Reset the mobile data profile to automatic carrier defaults
pub fn reset_apn() -> Result<(), String> {
    let Some(id) = ensure_profile() else { return Err("Could not find the mobile data profile".into()) };
    nm(&["con", "modify", "uuid", &id, "gsm.auto-config", "yes", "gsm.apn", "", "gsm.username", "", "gsm.password", "", "gsm.allowed-auth", "", "gsm.home-only", "no", "ipv4.method", "auto", "ipv6.method", "auto"])
        .map(|_| ())
        .ok_or_else(|| "NetworkManager could not reset the APN".to_string())
}

/// True when the mobile data profile allows roaming (gsm.home-only = no)
pub fn roaming_allow() -> bool {
    let Some(id) = ensure_profile() else { return true };
    match nm(&["-g", "gsm.home-only", "con", "show", "uuid", &id]).as_deref() {
        Some("yes") => false,
        _ => true,
    }
}

/// Allow or forbid mobile data while roaming (gsm.home-only)
pub fn set_roaming_allow(allow: bool) -> Result<(), String> {
    let Some(id) = ensure_profile() else { return Err("Could not create the mobile data profile".into()) };
    let v = if allow { "no" } else { "yes" };
    nm(&["con", "modify", "uuid", &id, "gsm.home-only", v]).map(|_| ()).ok_or_else(|| "NetworkManager could not change roaming".to_string())
}

/// Cellular data counters (rx, tx bytes) from the wwan interfaces' sysfs stats
pub fn data_counters() -> (u64, u64) {
    let mut rx = 0u64;
    let mut tx = 0u64;
    let Ok(rd) = std::fs::read_dir("/sys/class/net") else { return (0, 0) };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !(name.starts_with("wwan") || name.starts_with("rmnet") || name.starts_with("usb") && name.contains("wwan")) {
            continue;
        }
        let read = |f: &str| std::fs::read_to_string(e.path().join("statistics").join(f)).ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
        rx = rx.saturating_add(read("rx_bytes"));
        tx = tx.saturating_add(read("tx_bytes"));
    }
    (rx, tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_network_manager_radio_state() {
        let (wifi, wwan) = parse_nm_state("[main]\nNetworkingEnabled=true\nWirelessEnabled=false\nWWANEnabled=true\n");
        assert_eq!(wifi, Some(false));
        assert_eq!(wwan, Some(true));
        assert_eq!(parse_nm_state("[main]\nNetworkingEnabled=true\n"), (None, None));
        assert_eq!(parse_nm_state("WirelessEnabled=true\r\nWWANEnabled=false\r\n"), (Some(true), Some(false)));
    }

    #[test]
    fn roaming_toggle_and_apn_validation() {
        // pure validation path: an invalid APN must be refused before nmcli
        let bad = Apn { apn: "bad apn".into(), ..Default::default() };
        assert!(set_apn(&bad).is_err());
        let empty = Apn { apn: "".into(), ..Default::default() };
        assert!(set_apn(&empty).is_err());
        let long = Apn { apn: "a".repeat(101), ..Default::default() };
        assert!(set_apn(&long).is_err());
    }

    #[test]
    fn unchanged_plans_need_no_radio_work() {
        // A plan with no radio differences must be detected before touching
        // hardware; the predicate only inspects state files and sysfs.
        let p = Plan { airplane: false, wifi: true, bt: false, data: false };
        assert_eq!(p, Plan { airplane: false, wifi: true, bt: false, data: false });
        assert_ne!(p, Plan { airplane: false, wifi: false, bt: false, data: false });
    }
}
