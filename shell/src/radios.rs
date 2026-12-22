//! Serialize changes to NetworkManager, ModemManager and rfkill. A radio
//! preference is distinct from both registration and an active data bearer.
use crate::{modem, system};
use std::process::Command;
use std::sync::{Mutex, OnceLock, atomic::{AtomicBool, AtomicU64, Ordering}, mpsc};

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
    let bt_on = std::fs::read_dir("/sys/class/rfkill").into_iter().flatten().flatten().any(|d| {
        std::fs::read_to_string(d.path().join("type")).is_ok_and(|s| s.trim() == "bluetooth")
            && std::fs::read_to_string(d.path().join("soft")).is_ok_and(|s| s.trim() == "0")
    });
    if modem_on || bt_on || nm(&["-g", "WIFI,WWAN", "radio"]).as_deref() != Some("disabled:disabled") {
        system::helper(&["airplane", "on"]);
    }
}

#[derive(Copy, Clone, PartialEq)]
struct Plan { airplane: bool, wifi: bool, bt: bool, data: bool }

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
            let mut last = None;
            while let Ok((seq, plan)) = rx.recv() {
                let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
                if SEQUENCE.load(Ordering::Acquire) != seq { continue; }
                let ok = apply(seq, plan, last);
                last = ok.then_some(plan);
                if !ok {
                    let _ = slint::invoke_from_event_loop(move || {
                        if SEQUENCE.load(Ordering::Acquire) != seq { return; }
                        if let Some(ui) = crate::controller::ui_handle() {
                            crate::controller::toast(&ui, if plan.airplane { "Could not verify that all radios are off" }
                                else { "Some radio settings could not be applied" });
                        }
                    });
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
    if restore || last.is_some_and(|old| old.wifi != p.wifi) {
        ok &= nm(&["radio", "wifi", if p.wifi { "on" } else { "off" }]).is_some();
        ok &= system::wifi_on() == p.wifi;
    }
    if blocked() { return false; }
    if mobile && ready {
        NEXT_TRY.store(0, Ordering::Release);
        let st = modem::status();
        if st.state == "disabled" && st.lock.is_empty() { enable_modem(); }
        if p.data { maintain_data(&st); }
    }
    if blocked() { return false; }
    if restore || last.is_some_and(|old| old.bt != p.bt) {
        ok &= system::helper(&["bt", if p.bt { "on" } else { "off" }]);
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
