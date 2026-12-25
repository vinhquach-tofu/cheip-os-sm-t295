//! Chiamate e SMS tramite ModemManager (mmcli). Tutto passa da qui, così
//! quando il modem dei Lumia funzionerà in mainline la shell è già pronta.

use std::collections::HashMap;
use std::process::Command;

fn mmcli(args: &[&str]) -> Option<String> {
    let out = Command::new("mmcli").env("LC_ALL", "C.UTF-8").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Output "chiave : valore" di mmcli -K
pub fn parse_kv(s: &str) -> HashMap<String, String> {
    s.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(" : ")?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

/// Percorsi D-Bus in un elenco di mmcli (Call, SMS, Modem)
pub fn parse_paths(s: &str, kind: &str) -> Vec<String> {
    let needle = format!("/org/freedesktop/ModemManager1/{kind}/");
    s.split_whitespace().filter(|w| w.starts_with(&needle)).map(|w| w.to_string()).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub present: bool,
    pub operator: String,
    pub signal: i32,
    pub state: String,
    pub registration: String,
    pub tech: String,
    /// what the SIM asks before it works: "sim-pin", "sim-puk" or "" (none)
    pub lock: String,
    /// tries left for that code (-1 unknown)
    pub retries: i32,
    /// D-Bus path of the SIM
    pub sim: String,
    /// why the modem is "failed" ("sim-missing" with no SIM in)
    pub failed: String,
}

impl Status {
    pub fn registered(&self) -> bool {
        self.present && self.lock.is_empty() && self.failed.is_empty()
            && !matches!(self.state.as_str(), "disabled" | "disabling" | "failed" | "locked")
            && match self.registration.as_str() {
                "home" | "roaming" | "home-sms-only" | "roaming-sms-only" | "home-csfb-not-preferred" | "roaming-csfb-not-preferred" => true,
                "" | "unknown" => matches!(self.state.as_str(), "registered" | "connecting" | "connected" | "disconnecting"),
                _ => false,
            }
    }
}

/// Called every few seconds with the modem status, on the modem thread.
/// ModemManager leaves the modem off ("disabled") after the PIN and never
/// looks again at a modem it found without a SIM: switch it on once the SIM
/// is ready, and look for a SIM put in while the phone is on
pub fn keep_up(st: &Status) {
    use std::sync::Mutex;
    static LAST: Mutex<(u64, u64)> = Mutex::new((0, 0));
    let Ok(_guard) = crate::radios::LOCK.try_lock() else { return };
    if crate::radios::blocked() {
        crate::radios::check_airplane(st);
        return;
    }
    if !st.present {
        return;
    }
    let now = crate::keys::mono_secs();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if st.state == "disabled" && st.lock.is_empty() && (last.0 == 0 || now.saturating_sub(last.0) >= 20) {
        last.0 = now;
        crate::radios::enable_modem();
    }
    // no SIM: ModemManager probes again (a SIM slid in shows its PIN screen
    // or joins the network within a minute), at most once a minute
    if st.state == "failed" && st.failed == "sim-missing" && now.saturating_sub(last.1) >= 60 {
        last.1 = now;
        crate::system::helper(&["modem", "reprobe"]);
    }
    crate::radios::maintain_data(st);
}

pub fn status() -> Status {
    let Some(list) = mmcli(&["-L"]) else { return Status::default() };
    if parse_paths(&list, "Modem").is_empty() {
        return Status::default();
    }
    let kv = mmcli(&["-m", "any", "-K"]).map(|s| parse_kv(&s)).unwrap_or_default();
    status_from(&kv)
}

pub fn status_from(kv: &HashMap<String, String>) -> Status {
    let get = |k: &str| kv.get(k).cloned().filter(|v| v != "--").unwrap_or_default();
    let operator = clean_operator(&get("modem.3gpp.operator-name"));
    Status {
        present: !get("modem.generic.state").is_empty(),
        operator,
        signal: get("modem.generic.signal-quality.value").parse().unwrap_or(0),
        state: get("modem.generic.state"),
        registration: get("modem.3gpp.registration-state"),
        tech: (1..=8).map(|i| get(&format!("modem.generic.access-technologies.value[{i}]")))
            .chain([get("modem.generic.access-technologies")]).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "),
        lock: {
            let l = get("modem.generic.unlock-required");
            if l == "none" { String::new() } else { l }
        },
        retries: (1..=6)
            .filter_map(|i| kv.get(&format!("modem.generic.unlock-retries.value[{i}]")))
            .find_map(|v| {
                let l = get("modem.generic.unlock-required");
                let (name, n) = v.split_once(" (")?;
                (name.trim() == l).then(|| n.trim_end_matches(')').parse().ok()).flatten()
            })
            .unwrap_or(-1),
        sim: get("modem.generic.sim"),
        failed: get("modem.generic.state-failed-reason"),
    }
}

/// The SIM PIN: true when the SIM accepted it
pub fn unlock_pin(sim: &str, pin: &str) -> bool {
    if sim.is_empty() || pin.is_empty() || !pin.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    mmcli(&["-i", sim, &format!("--pin={pin}")]).is_some()
}

/// The PUK (after three wrong PINs) and a new PIN
pub fn unlock_puk(sim: &str, puk: &str, new_pin: &str) -> bool {
    if sim.is_empty() || !puk.chars().all(|c| c.is_ascii_digit()) || !new_pin.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    mmcli(&["-i", sim, &format!("--puk={puk}"), &format!("--pin={new_pin}")]).is_some()
}

/// GPS through the modem (QMI location): on or off
pub fn set_location(on: bool) -> bool {
    if on && crate::radios::blocked() { return false; }
    if on {
        mmcli(&["-m", "any", "--location-enable-gps-nmea", "--location-enable-gps-raw"]).is_some()
    } else {
        mmcli(&["-m", "any", "--location-disable-gps-nmea", "--location-disable-gps-raw"]).is_some()
    }
}

/// The last fix, if the GPS has one: (latitude, longitude). Through
/// ModemManager when it runs the modem; without a SIM it gives up on the
/// modem, and the GPS is asked directly (cheip-helper modem gps-on)
pub fn location() -> Option<(f64, f64)> {
    if crate::radios::blocked() { return None; }
    let mm = || -> Option<(f64, f64)> {
        let kv = parse_kv(&mmcli(&["-m", "any", "--location-get", "-K"])?);
        let lat: f64 = kv.get("modem.location.gps.latitude")?.parse().ok()?;
        let lon: f64 = kv.get("modem.location.gps.longitude")?.parse().ok()?;
        Some((lat, lon))
    };
    mm().filter(|(a, b)| *a != 0.0 || *b != 0.0).or_else(gnss)
}

/// The GPS without ModemManager: asked to run (again) at most once a
/// minute, the last NMEA line read from what the helper writes
fn gnss() -> Option<(f64, f64)> {
    static ASKED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut a = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if a.is_none_or(|t| t.elapsed().as_secs() >= 60) {
            *a = Some(std::time::Instant::now());
            std::thread::spawn(|| {
                crate::system::helper(&["modem", "gps-on"]);
            });
        }
    }
    let f = std::path::Path::new("/run/cheip-gnss/nmea");
    // a fix older than half a minute is not where the phone is now
    let fresh = std::fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() < 30);
    if !fresh {
        return None;
    }
    nmea_fix(&std::fs::read_to_string(f).ok()?)
}

/// latitude and longitude of a GGA (with a fix) or RMC (valid) sentence
pub fn nmea_fix(line: &str) -> Option<(f64, f64)> {
    let p: Vec<&str> = line.trim().split(',').collect();
    let (lat, ns, lon, ew) = if p.first()?.ends_with("GGA") {
        if p.get(6)?.parse::<u32>().unwrap_or(0) == 0 {
            return None;
        }
        (p.get(2)?, p.get(3)?, p.get(4)?, p.get(5)?)
    } else if p.first()?.ends_with("RMC") {
        if *p.get(2)? != "A" {
            return None;
        }
        (p.get(3)?, p.get(4)?, p.get(5)?, p.get(6)?)
    } else {
        return None;
    };
    let deg = |v: &str, d: usize| -> Option<f64> {
        let whole: f64 = v.get(..d)?.parse().ok()?;
        let min: f64 = v.get(d..)?.parse().ok()?;
        Some(whole + min / 60.0)
    };
    let mut la = deg(lat, 2)?;
    let mut lo = deg(lon, 3)?;
    if *ns == "S" {
        la = -la;
    }
    if *ew == "W" {
        lo = -lo;
    }
    Some((la, lo))
}

#[cfg(test)]
mod gnss_tests {
    #[test]
    fn reads_a_fix() {
        let (la, lo) = super::nmea_fix("$GPGGA,123519,4543.530,N,00837.740,E,1,08,0.9,545.4,M,46.9,M,,*47").unwrap();
        assert!((la - 45.7255).abs() < 1e-3 && (lo - 8.629).abs() < 1e-3);
        assert!(super::nmea_fix("$GPGGA,,,,,,0,,,,,,,,*66").is_none());
        assert!(super::nmea_fix("$GPRMC,,V,,,,,,,,,,N*53").is_none());
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub path: String,
    pub number: String,
    pub incoming: bool,
    pub state: String,
}

pub fn call_from(path: &str, kv: &HashMap<String, String>) -> Call {
    let get = |k: &str| kv.get(k).cloned().unwrap_or_default();
    Call {
        path: path.to_string(),
        number: get("call.properties.number"),
        incoming: get("call.properties.direction") == "incoming",
        state: get("call.properties.state"),
    }
}

pub fn calls() -> Vec<Call> {
    let Some(list) = mmcli(&["-m", "any", "--voice-list-calls"]) else { return vec![] };
    parse_paths(&list, "Call")
        .into_iter()
        .filter_map(|p| mmcli(&["-o", &p, "-K"]).map(|s| call_from(&p, &parse_kv(&s))))
        .collect()
}

/// Avvia una chiamata, restituisce il percorso D-Bus
pub fn dial(number: &str) -> Option<String> {
    let clean: String = number.chars().filter(|c| c.is_ascii_digit() || *c == '+' || *c == '*' || *c == '#').collect();
    if clean.is_empty() {
        return None;
    }
    let out = mmcli(&["-m", "any", &format!("--voice-create-call=number={clean}")])?;
    let path = parse_paths(&out, "Call").into_iter().next()?;
    mmcli(&["-o", &path, "--start"])?;
    Some(path)
}

pub fn accept(path: &str) -> bool {
    mmcli(&["-o", path, "--accept"]).is_some()
}

/// A keypad tone during the call (IVR menus)
pub fn dtmf(path: &str, tone: &str) -> bool {
    mmcli(&["-o", path, &format!("--send-dtmf={tone}")]).is_some()
}

/// Puts the active call on hold, or brings the held one back
/// (ModemManager: hold the active calls, take the held or waiting one)
pub fn hold_swap() {
    let _ = mmcli(&["-m", "any", "--voice-hold-and-accept"]);
}

/// Microphone off during a call
pub fn set_mic_mute(on: bool) {
    crate::voice::mute(on);
}

/// Loudspeaker or earpiece during a call
pub fn set_speaker(on: bool) {
    crate::voice::route(on);
}

pub fn hangup(path: &str) -> bool {
    mmcli(&["-o", path, "--hangup"]).is_some()
}

/// True when `number` is a carrier USSD code such as `*101#` or `*102#`
pub fn is_ussd(number: &str) -> bool {
    let clean: String = number.chars().filter(|c| !c.is_whitespace()).collect();
    (3..=182).contains(&clean.len())
        && (clean.starts_with('*') || clean.starts_with('#'))
        && clean.ends_with('#')
        && clean.chars().all(|c| c.is_ascii_digit() || c == '*' || c == '#')
}

/// A USSD reply from the carrier. `interactive` is true when the session is
/// waiting for the user to type an answer to a menu (ModemManager status
/// `user-response`); a plain reply is closed right away.
#[derive(Clone, Debug, PartialEq)]
pub struct UssdReply {
    pub text: String,
    pub interactive: bool,
}

fn ussd_state() -> Option<String> {
    let state = mmcli(&["-m", "any", "-K", "--3gpp-ussd-status"])?;
    parse_kv(&state).get("modem.3gpp.ussd.status").cloned()
}

/// Ends the current USSD session (ModemManager leaves it `active` or
/// `user-response` after a reply). Safe to call when no session is open.
pub fn cancel_ussd() -> bool {
    match ussd_state().as_deref() {
        Some("idle") | None => return true,
        _ => {}
    }
    let _ = mmcli(&["-m", "any", "--timeout=15", "--3gpp-ussd-cancel"]);
    matches!(ussd_state().as_deref(), Some("idle") | None)
}

/// Serializes USSD initiate/respond so a reply cannot race a new request.
static USSD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Send a 3GPP USSD code (e.g. `*101#`) and return the operator reply text
pub fn ussd_ex(code: &str) -> Result<UssdReply, String> {
    let _session = USSD_LOCK.try_lock().map_err(|_| "A USSD request is already in progress")?;
    if !is_ussd(code) { return Err("Invalid USSD code".into()); }
    if crate::radios::blocked() || !status().registered() { return Err("Wait for the SIM to register on a network".into()); }
    let state = ussd_state().ok_or("USSD is unavailable on this modem")?;
    match state.as_str() {
        "idle" => (),
        // A session left open by an earlier code (a menu never answered, or
        // a carrier that kept it active after its reply) must not block the
        // next code the user dials: close that stale session first, then
        // send this new user-initiated code.
        "active" | "user-response" => {
            let _ = mmcli(&["-m", "any", "--timeout=15", "--3gpp-ussd-cancel"]);
            if ussd_state().as_deref() != Some("idle") {
                return Err("A USSD session is already active".into());
            }
        }
        _ => return Err("USSD service is not ready".into()),
    }
    let clean: String = code.split_whitespace().collect();
    // One explicit user action, one request. A timeout does not mean a
    // chargeable transaction failed: never retry through a second AT/QMI path.
    if crate::radios::blocked() { return Err("Airplane mode is on".into()); }
    let out = Command::new("mmcli")
        .env("LC_ALL", "C.UTF-8").args(["-m", "any", "--timeout=90", &format!("--3gpp-ussd-initiate={clean}")])
        .output()
        .map_err(|e| format!("mmcli failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        // clear any half-open session; the request itself is never retried
        let _ = mmcli(&["-m", "any", "--timeout=15", "--3gpp-ussd-cancel"]);
        return Err(if stderr.is_empty() { "USSD request failed".into() } else { stderr });
    }
    let text = ussd_reply(&stdout).ok_or_else(|| {
        let _ = mmcli(&["-m", "any", "--timeout=15", "--3gpp-ussd-cancel"]);
        "Request sent without a network reply".to_string()
    })?;
    // Only a carrier menu that waits for input stays open. A plain reply is
    // closed here so the next *101# works immediately.
    let interactive = ussd_state().as_deref() == Some("user-response");
    if !interactive {
        let _ = mmcli(&["-m", "any", "--timeout=15", "--3gpp-ussd-cancel"]);
    }
    Ok(UssdReply { text: text.to_string(), interactive })
}

/// Send the user's answer to a carrier USSD menu that is waiting for input
pub fn respond_ussd(input: &str) -> Result<UssdReply, String> {
    let _session = USSD_LOCK.try_lock().map_err(|_| "A USSD request is already in progress")?;
    let clean: String = input.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.is_empty() { return Err("Enter a reply".into()); }
    if crate::radios::blocked() { return Err("Airplane mode is on".into()); }
    match ussd_state().as_deref() {
        Some("user-response") => (),
        Some("active") => return Err("The USSD session is not waiting for a reply".into()),
        Some("idle") | None => return Err("No USSD session to answer".into()),
        _ => return Err("USSD service is not ready".into()),
    }
    let out = Command::new("mmcli")
        .env("LC_ALL", "C.UTF-8").args(["-m", "any", "--timeout=90", &format!("--3gpp-ussd-respond={clean}")])
        .output()
        .map_err(|e| format!("mmcli failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        let _ = mmcli(&["-m", "any", "--timeout=15", "--3gpp-ussd-cancel"]);
        return Err(if stderr.is_empty() { "USSD reply failed".into() } else { stderr });
    }
    let text = ussd_reply(&stdout).ok_or_else(|| {
        let _ = mmcli(&["-m", "any", "--timeout=15", "--3gpp-ussd-cancel"]);
        "Reply sent without a network reply".to_string()
    })?;
    let interactive = ussd_state().as_deref() == Some("user-response");
    if !interactive {
        let _ = mmcli(&["-m", "any", "--timeout=15", "--3gpp-ussd-cancel"]);
    }
    Ok(UssdReply { text: text.to_string(), interactive })
}

/// One-shot USSD (lab tools): returns the reply text and always closes the
/// session, even when the carrier sent a menu waiting for input.
pub fn ussd(code: &str) -> Result<String, String> {
    let r = ussd_ex(code)?;
    if r.interactive {
        let _ = cancel_ussd();
    }
    Ok(r.text)
}

fn ussd_reply(text: &str) -> Option<&str> {
    let s = text.split_once("reply from network:").map_or(text, |(_, v)| v).trim();
    let s = s.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')).unwrap_or(s).trim();
    (!matches!(s, "" | "--" | "(null)")).then_some(s)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sms {
    pub path: String,
    pub number: String,
    pub text: String,
    /// RFC 3339 dal modem
    pub timestamp: String,
    pub outgoing: bool,
}

pub fn sms_from(path: &str, kv: &HashMap<String, String>) -> Sms {
    let get = |k: &str| kv.get(k).cloned().unwrap_or_default();
    Sms {
        path: path.to_string(),
        number: get("sms.content.number"),
        text: get("sms.content.text"),
        timestamp: get("sms.properties.timestamp"),
        outgoing: get("sms.properties.pdu-type") == "submit",
    }
}

/// SMS ricevuti completi presenti nel modem
pub fn received_sms() -> Vec<Sms> {
    let Some(list) = mmcli(&["-m", "any", "--messaging-list-sms"]) else { return vec![] };
    parse_paths(&list, "SMS")
        .into_iter()
        .filter_map(|p| {
            let kv = parse_kv(&mmcli(&["-s", &p, "-K"])?);
            (kv.get("sms.properties.state").map(String::as_str) == Some("received")).then(|| sms_from(&p, &kv))
        })
        .collect()
}

pub fn delete_sms(path: &str) {
    mmcli(&["-m", "any", &format!("--messaging-delete-sms={path}")]);
}

/// mmcli separa i campi con la virgola e usa gli apici per i valori:
/// gli apici nel testo diventano apostrofi tipografici
pub fn sms_create_arg(number: &str, text: &str) -> String {
    let text = text.replace('\'', "\u{2019}");
    let number: String = number.chars().filter(|c| c.is_ascii_digit() || *c == '+').collect();
    format!("--messaging-create-sms=text='{text}',number='{number}'")
}

pub fn send_sms(number: &str, text: &str) -> bool {
    let Some(out) = mmcli(&["-m", "any", &sms_create_arg(number, text)]) else { return false };
    let Some(path) = parse_paths(&out, "SMS").into_iter().next() else { return false };
    mmcli(&["-s", &path, "--send"]).is_some()
}

/// Decode UCS-2/UTF-16BE hex strings that some modems (and Samsung's
/// gtolte QMI modem) return as the operator name, e.g.
/// "005600300035 005600300035" -> "V05". Anything that is not clean hex
/// text is returned unchanged, and repeated identical groups collapse.
pub fn decode_ucs2_hex(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return String::new();
    }
    let decode_tok = |tok: &str| -> Option<String> {
        if tok.len() < 4 || tok.len() % 4 != 0 || !tok.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut units = Vec::new();
        for ch in tok.as_bytes().chunks(4) {
            let h = std::str::from_utf8(ch).ok()?;
            units.push(u16::from_str_radix(h, 16).ok()?);
        }
        let mut out = String::new();
        let mut i = 0;
        while i < units.len() {
            let u = units[i];
            if (0xD800..0xDC00).contains(&u) && i + 1 < units.len() && (0xDC00..0xE000).contains(&units[i + 1]) {
                let c = 0x10000 + (((u as u32 - 0xD800) << 10) | (units[i + 1] as u32 - 0xDC00));
                out.push(char::from_u32(c)?);
                i += 2;
            } else {
                if (0xD800..0xE000).contains(&u) {
                    return None;
                }
                let ch = char::from_u32(u as u32)?;
                if ch.is_control() {
                    return None;
                }
                out.push(ch);
                i += 1;
            }
        }
        Some(out)
    };
    let mut decoded: Vec<String> = Vec::new();
    for tok in t.split_whitespace() {
        match decode_tok(tok) {
            Some(d) => decoded.push(d),
            None => return t.to_string(),
        }
    }
    decoded.dedup();
    let mut out = decoded.concat();
    let chars: Vec<char> = out.chars().collect();
    if chars.len() >= 2 && chars.len() % 2 == 0 {
        let (a, b) = chars.split_at(chars.len() / 2);
        if a == b {
            out = a.iter().collect();
        }
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        t.to_string()
    } else {
        out
    }
}

fn clean_operator(raw: &str) -> String {
    let dec = decode_ucs2_hex(raw);
    let parts: Vec<&str> = dec.split_whitespace().collect();
    if parts.len() == 2 && parts[0].eq_ignore_ascii_case(parts[1]) {
        parts[0].to_string()
    } else {
        dec
    }
}

fn mmcli_err(args: &[&str]) -> Result<String, String> {
    let out = Command::new("mmcli")
        .env("LC_ALL", "C.UTF-8")
        .args(args)
        .output()
        .map_err(|e| format!("mmcli failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(if stderr.is_empty() { "The modem refused the request".into() } else { stderr })
    }
}

/// Raw `mmcli -m any -K` values (keys like `modem.generic.*`, `modem.3gpp.*`)
pub fn raw_modem() -> HashMap<String, String> {
    mmcli(&["-m", "any", "-K"]).map(|s| parse_kv(&s)).unwrap_or_default()
}

/// Raw `mmcli -i any -K` values for the active SIM
pub fn raw_sim() -> HashMap<String, String> {
    mmcli(&["-i", "any", "-K"]).map(|s| parse_kv(&s)).unwrap_or_default()
}

fn parse_mode_list(v: &str) -> String {
    let a = v.split("allowed:").nth(1).unwrap_or("").split(';').next().unwrap_or("").trim();
    if a.is_empty() || a == "--" {
        return String::new();
    }
    let mut m: Vec<&str> = a
        .split(',')
        .map(|x| x.trim())
        .filter(|x| matches!(*x, "2g" | "3g" | "4g" | "5g"))
        .collect();
    m.sort_by_key(|x| match *x {
        "4g" => 0,
        "3g" => 1,
        "2g" => 2,
        _ => 3,
    });
    m.join("|")
}

/// Allowed network modes currently configured, e.g. "4g|3g|2g"
pub fn current_modes() -> String {
    let kv = raw_modem();
    if let Some(v) = kv.get("modem.generic.current-modes") {
        let m = parse_mode_list(v);
        if !m.is_empty() {
            return m;
        }
    }
    for i in 1..=8 {
        if let Some(v) = kv.get(&format!("modem.generic.current-modes.value[{i}]")) {
            let m = parse_mode_list(v);
            if !m.is_empty() {
                return m;
            }
        }
    }
    kv.get("modem.generic.supported-modes")
        .map(|v| parse_mode_list(v))
        .unwrap_or_default()
}

/// Set allowed modes through ModemManager ("4g|3g|2g", "4g|3g", "4g", "3g", "2g")
pub fn set_allowed_modes(mode: &str) -> Result<(), String> {
    if !matches!(mode, "4g|3g|2g" | "4g|3g" | "4g" | "3g" | "2g") {
        return Err("Unsupported network mode".into());
    }
    mmcli_err(&["-m", "any", "--timeout=30", &format!("--set-allowed-modes={mode}")]).map(|_| ())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    pub name: String,
    pub code: String,
    pub tech: String,
    pub status: String,
}

fn tech_label(raw: &str) -> String {
    let t = raw.trim().trim_matches('\'').trim_matches('"').to_lowercase();
    match t.as_str() {
        "lte" => "LTE".into(),
        "gsm" | "gsm-compact" => "2G".into(),
        "umts" | "hsdpa" | "hsupa" | "hspa" | "hspa+" => "3G".into(),
        "5gnr" | "nr5g" | "5g" => "5G".into(),
        "cdma" | "evdo" | "evdo0" | "evdoa" | "evdob" => "CDMA".into(),
        _ => String::new(),
    }
}

fn parse_scan_value(v: &str) -> Option<Network> {
    let parts: Vec<String> = v
        .split(|c| c == ',' || c == '|')
        .map(|s| s.trim().trim_matches('\'').trim_matches('"').trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let mut code = String::new();
    let mut tech = String::new();
    let mut status = String::new();
    let mut name_parts: Vec<String> = Vec::new();
    for p in parts {
        let digits: String = p.chars().filter(|c| c.is_ascii_digit()).collect();
        let low = p.to_lowercase();
        if code.is_empty() && (5..=6).contains(&digits.len()) && digits.len() == p.len() {
            code = digits;
        } else if tech.is_empty() && !tech_label(&p).is_empty() {
            tech = tech_label(&p);
        } else if status.is_empty() && (low.contains("available") || low.contains("current") || low.contains("forbidden") || low.contains("unknown")) {
            status = low;
        } else if let Some(eq) = p.find(':') {
            // "mccmnc: 45201" / "operator-name: VinaPhone" style values
            let key = p[..eq].trim().to_lowercase();
            let val = p[eq + 1..].trim().trim_matches('\'').trim_matches('"').trim().to_string();
            if key.contains("operator") || key.contains("name") {
                if !val.is_empty() {
                    name_parts.push(val);
                }
            } else if key.contains("mccmnc") || key.contains("code") {
                let d: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
                if code.is_empty() && (5..=6).contains(&d.len()) {
                    code = d;
                }
            } else if key.contains("tech") {
                let tl = tech_label(&val);
                if tech.is_empty() && !tl.is_empty() {
                    tech = tl;
                }
            }
        } else {
            name_parts.push(p);
        }
    }
    if code.is_empty() {
        return None;
    }
    let name = if name_parts.is_empty() { code.clone() } else { name_parts.join(" ") };
    Some(Network { name, code, tech, status })
}

/// Scan for available networks (`mmcli --3gpp-scan`). Handles both the
/// key-value output and the human table of different ModemManager versions.
pub fn scan_networks() -> Result<Vec<Network>, String> {
    let out = match mmcli_err(&["-m", "any", "--timeout=90", "-K", "--3gpp-scan"]) {
        Ok(o) if o.contains("scan-networks") => o,
        _ => mmcli_err(&["-m", "any", "--timeout=90", "--3gpp-scan"])?,
    };
    let mut nets: Vec<Network> = Vec::new();
    for line in out.lines() {
        let Some((k, v)) = line.split_once(" : ") else { continue };
        if k.trim().starts_with("modem.3gpp.scan-networks.value") {
            if let Some(n) = parse_scan_value(v) {
                nets.push(n);
            }
        }
    }
    if nets.is_empty() {
        for line in out.lines() {
            if !line.contains('|') {
                continue;
            }
            let cols: Vec<&str> = line.split('|').map(|c| c.trim()).collect();
            if cols.len() < 4 {
                continue;
            }
            let (mcc, mnc) = (cols[0], cols[1]);
            if mcc.is_empty() || mnc.is_empty() || !mcc.chars().all(|c| c.is_ascii_digit()) || !mnc.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let code = format!("{mcc}{mnc}");
            let tech = tech_label(cols[3]);
            let tech = if tech.is_empty() { cols[3].to_string() } else { tech };
            nets.push(Network {
                name: cols[2].to_string(),
                code,
                tech,
                status: cols.get(4).map(|s| s.to_string()).unwrap_or_default(),
            });
        }
    }
    let mut seen = std::collections::HashSet::new();
    nets.retain(|n| seen.insert(format!("{}|{}", n.code, n.tech)));
    if nets.is_empty() {
        if out.trim().is_empty() {
            return Err("No networks found".into());
        }
        return Err("The scan returned no usable networks".into());
    }
    Ok(nets)
}

/// Register manually on a carrier (MCC+MNC), or automatically with an empty code
pub fn register_network(plmn: &str) -> Result<(), String> {
    let code: String = plmn.chars().filter(|c| c.is_ascii_digit()).collect();
    if code.is_empty() {
        return mmcli_err(&["-m", "any", "--timeout=120", "--3gpp-register-home"]).map(|_| ());
    }
    if !(5..=6).contains(&code.len()) {
        return Err("Invalid carrier code".into());
    }
    mmcli_err(&["-m", "any", "--timeout=120", &format!("--3gpp-register-in-operator={code}")]).map(|_| ())
}

/// RSSI/RSRP in dBm from `mmcli --signal-get -K`, when the modem reports it
pub fn signal_dbm() -> Option<i32> {
    let out = mmcli(&["-m", "any", "--signal-get", "-K"])?;
    let kv = parse_kv(&out);
    let mut best: Option<i32> = None;
    for (k, v) in &kv {
        let lk = k.to_lowercase();
        if !(lk.ends_with(".rsrp") || lk.ends_with(".rssi") || lk.ends_with(".rsrp-value") || lk.ends_with(".rssi-value")) {
            continue;
        }
        let num: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
        let Ok(n) = num.parse::<i32>() else { continue };
        if n == 0 || n > 0 {
            continue;
        }
        // Prefer RSRP (LTE) over generic RSSI
        if lk.ends_with(".rsrp") || lk.ends_with(".rsrp-value") {
            return Some(n);
        }
        best = Some(n);
    }
    best
}

/// SIM PIN state (PIN1 request enabled, retries left)
pub fn sim_pin_enabled() -> bool {
    let kv = raw_sim();
    matches!(kv.get("sim.properties.pin1-enabled").map(|s| s.as_str()), Some("yes") | Some("true"))
}

pub fn sim_pin_retries() -> i32 {
    let kv = raw_sim();
    kv.get("sim.properties.pin1-retries").and_then(|v| v.parse().ok()).unwrap_or(-1)
}

/// Enable or disable the SIM PIN request (the current PIN is required)
pub fn set_pin_enabled(sim: &str, pin: &str, enable: bool) -> Result<(), String> {
    if sim.is_empty() {
        return Err("No SIM found".into());
    }
    if pin.is_empty() || !pin.chars().all(|c| c.is_ascii_digit()) {
        return Err("Enter the current SIM PIN".into());
    }
    let flag = if enable { "--enable-pin" } else { "--disable-pin" };
    mmcli_err(&["-i", sim, flag, &format!("--pin={pin}")]).map(|_| ())
}

/// Change the SIM PIN (old PIN + new 4-8 digit PIN)
pub fn change_pin(sim: &str, old: &str, new: &str) -> Result<(), String> {
    if sim.is_empty() {
        return Err("No SIM found".into());
    }
    if old.is_empty() || !old.chars().all(|c| c.is_ascii_digit()) {
        return Err("Enter the current SIM PIN".into());
    }
    if !(4..=8).contains(&new.len()) || !new.chars().all(|c| c.is_ascii_digit()) {
        return Err("The new PIN must be 4 to 8 digits".into());
    }
    if old == new {
        return Err("The new PIN is the same as the old one".into());
    }
    mmcli_err(&["-i", sim, &format!("--pin={old}"), &format!("--change-pin={new}")]).map(|_| ())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub operator: String,
    pub operator_code: String,
    pub registration: String,
    pub tech: String,
    pub signal_pct: i32,
    pub signal_dbm: Option<i32>,
    pub packet: String,
    pub roaming: bool,
    pub imei: String,
    pub imsi: String,
    pub iccid: String,
    pub mcc: String,
    pub mnc: String,
    pub pin_enabled: bool,
    pub pin_retries: i32,
    pub sim_active: bool,
    pub sim_lock: String,
}

pub fn details(st: &Status) -> Details {
    let kv = raw_modem();
    let skv = raw_sim();
    let g = |k: &str| kv.get(k).cloned().filter(|v| v != "--").unwrap_or_default();
    let sg = |k: &str| skv.get(k).cloned().filter(|v| v != "--").unwrap_or_default();
    let operator = if !st.operator.is_empty() { st.operator.clone() } else { clean_operator(&g("modem.3gpp.operator-name")) };
    let mut code = g("modem.3gpp.operator-code");
    if code.is_empty() || !(5..=6).contains(&code.len()) {
        code = sg("sim.properties.operator-code");
    }
    let (mcc, mnc) = if code.len() >= 5 { (code[..3].to_string(), code[3..].to_string()) } else { (String::new(), String::new()) };
    let registration = if st.registration.is_empty() { g("modem.3gpp.registration-state") } else { st.registration.clone() };
    let tech = st.tech.clone();
    let packet = g("modem.3gpp.packet-service-state");
    let imei = g("modem.generic.equipment-identifier");
    let sim_active = sg("sim.properties.active") == "yes" || sg("sim.properties.active") == "true";
    Details {
        operator,
        operator_code: code,
        roaming: registration == "roaming" || registration.starts_with("roaming"),
        registration,
        tech,
        signal_pct: st.signal,
        signal_dbm: signal_dbm(),
        packet,
        imei,
        imsi: sg("sim.properties.imsi"),
        iccid: sg("sim.properties.iccid"),
        mcc,
        mnc,
        pin_enabled: matches!(sg("sim.properties.pin1-enabled").as_str(), "yes" | "true"),
        pin_retries: sg("sim.properties.pin1-retries").parse().unwrap_or(-1),
        sim_active,
        sim_lock: st.lock.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEM: &str = "modem.generic.state                          : registered
modem.generic.signal-quality.value           : 67
modem.generic.access-technologies.value[1]   : lte
modem.3gpp.operator-name                     : TIM";

    #[test]
    fn modem_status() {
        let s = status_from(&parse_kv(MODEM));
        assert_eq!(s.operator, "TIM");
        assert_eq!(s.signal, 67);
        assert_eq!(s.state, "registered");
        assert_eq!(s.tech, "lte");
    }

    #[test]
    fn decodes_ucs2_operator_names() {
        assert_eq!(decode_ucs2_hex("005600300035 005600300035"), "V05");
        assert_eq!(decode_ucs2_hex("005600300035005600300035"), "V05");
        assert_eq!(decode_ucs2_hex("0056006900650074006E0061006D"), "Vietnam");
        assert_eq!(decode_ucs2_hex("TIM"), "TIM");
        assert_eq!(decode_ucs2_hex(""), "");
        let s = status_from(&parse_kv("modem.generic.state : registered\nmodem.3gpp.operator-name : 005600300035 005600300035"));
        assert_eq!(s.operator, "V05");
        let n = parse_scan_value("45201, VinaPhone, lte, available").unwrap();
        assert_eq!((n.code.as_str(), n.name.as_str(), n.tech.as_str()), ("45201", "VinaPhone", "LTE"));
    }

    #[test]
    fn call_and_paths() {
        let list = "    /org/freedesktop/ModemManager1/Call/3 incoming (ringing-in)\n";
        assert_eq!(parse_paths(list, "Call"), vec!["/org/freedesktop/ModemManager1/Call/3"]);
        let kv = parse_kv("call.properties.number    : +393331234567\ncall.properties.direction : incoming\ncall.properties.state     : ringing-in");
        let c = call_from("/x", &kv);
        assert!(c.incoming);
        assert_eq!(c.state, "ringing-in");
        assert_eq!(c.number, "+393331234567");
    }

    #[test]
    fn sms_parse_and_escape() {
        let kv = parse_kv("sms.content.number : +39333\nsms.content.text : Ci vediamo alle 8 : ok\nsms.properties.pdu-type : deliver\nsms.properties.timestamp : 2026-11-25T22:47:00+01:00");
        let s = sms_from("/s", &kv);
        assert_eq!(s.text, "Ci vediamo alle 8 : ok");
        assert!(!s.outgoing);
        assert_eq!(sms_create_arg("+39 333-1", "l'ora"), "--messaging-create-sms=text='l\u{2019}ora',number='+393331'");
    }
}

/// Mobile data: NetworkManager needs a mobile connection with the operator's
/// APN. Made once, from the operator code of the SIM and the public list of
/// Use the SIM's home operator, never the visited network while roaming.
pub fn home_operator() -> Option<String> {
    let kv = parse_kv(&mmcli(&["-i", "any", "-K"])?);
    kv.get("sim.properties.operator-code").filter(|v| valid_code(v)).cloned()
}

fn valid_code(code: &str) -> bool {
    (5..=6).contains(&code.len()) && code.bytes().all(|c| c.is_ascii_digit())
}

/// The internet APN of an operator (MCC+MNC, "22201" or "45205") from
/// serviceproviders.xml, with built-in fallback for common carriers.
pub fn apn_for(code: &str) -> Option<String> {
    if !valid_code(code) {
        return None;
    }
    let (mcc, mnc) = code.split_at(3);
    if let Ok(xml) = std::fs::read_to_string("/usr/share/mobile-broadband-provider-info/serviceproviders.xml") {
        if let Some(apn) = apn_in(&xml, mcc, mnc) {
            return Some(apn);
        }
    }
    // Built-in fallbacks (Vietnam carriers when mobile-broadband-provider-info is missing)
    match code {
        "45201" => Some("m-wap".into()),
        "45202" => Some("m3-world".into()),
        "45204" => Some("v-internet".into()),
        "45205" | "45207" => Some("internet".into()),
        "45208" => Some("e-internet".into()),
        _ => None,
    }
}

pub fn apn_in(xml: &str, mcc: &str, mnc: &str) -> Option<String> {
    let mut untyped = None;
    for section in xml.split("<gsm>").skip(1) {
        let Some((gsm, _)) = section.split_once("</gsm>") else { continue };
        let matches = gsm.split("<network-id").skip(1).any(|n| {
            let n = n.split('>').next().unwrap_or("");
            let get = |k: &str| n.split(&format!("{k}=\"")).nth(1).and_then(|v| v.split('"').next()).unwrap_or("");
            get("mcc") == mcc && get("mnc") == mnc
        });
        if !matches {
            continue;
        }
        for entry in gsm.split("<apn ").skip(1) {
            let Some((head, rest)) = entry.split_once('>') else { continue };
            let Some((_, value)) = head.split_once("value=\"") else { continue };
            let Some((apn, _)) = value.split_once('"') else { continue };
            if apn.is_empty() || !apn.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) { continue; }
            let body = rest.split("</apn>").next().unwrap_or("");
            if body.contains("<usage type=\"internet\"") { return Some(apn.into()); }
            if !body.contains("<usage") && untyped.is_none() { untyped = Some(apn.into()); }
        }
    }
    untyped
}

#[cfg(test)]
mod apn_tests {
    #[test]
    fn registration_without_packet_service() {
        let mut st = super::status_from(&super::parse_kv("modem.generic.state : registered\nmodem.3gpp.registration-state : home\nmodem.3gpp.packet-service-state : detached"));
        assert!(st.registered());
        st.registration = "denied".into();
        assert!(!st.registered());
        st.registration = "roaming".into();
        st.state = "disabled".into();
        assert!(!st.registered());
        assert!(!super::status_from(&Default::default()).present);
    }

    #[test]
    fn skip_cdma_mms_and_other_operator_codes() {
        let xml = r#"<provider><cdma/></provider><provider><gsm><network-id mcc="310" mnc="01"/><apn value="wrong"/></gsm></provider>
        <provider><gsm><network-id mcc="310" mnc="001"/><apn value="mms"><usage type="mms"/></apn></gsm></provider>
        <provider><gsm><network-id mcc="310" mnc="001"/><apn value="data.example"><usage type="internet"/></apn></gsm></provider>"#;
        assert_eq!(super::apn_in(xml, "310", "001").as_deref(), Some("data.example"));
        assert_eq!(super::apn_for("1\u{1f34f}"), None);
        assert!(!super::is_ussd("*101#;*102#"));
        assert_eq!(super::ussd_reply("USSD session initiated; new reply from network: 'Today's balance: 10\nMore: *101#'"), Some("Today's balance: 10\nMore: *101#"));
        assert_eq!(super::ussd_reply("new reply from network: ''"), None);
    }
    #[test]
    fn finds_internet_apn() {
        let xml = r#"<serviceproviders><country code="it"><provider><name>TIM</name><gsm>
            <network-id mcc="222" mnc="01"/>
            <apn value="wap.tim.it"><usage type="wap"/></apn>
            <apn value="ibox.tim.it"><usage type="internet"/></apn></gsm></provider>
            <provider><name>Iliad</name><gsm><network-id mcc="222" mnc="50"/><apn value="iliad"><usage type="internet"/></apn></gsm></provider>
            </country></serviceproviders>"#;
        assert_eq!(super::apn_in(xml, "222", "01").as_deref(), Some("ibox.tim.it"));
        assert_eq!(super::apn_in(xml, "222", "50").as_deref(), Some("iliad"));
        assert_eq!(super::apn_in(xml, "222", "99"), None);
        assert!(super::is_ussd("*101#"));
        assert!(super::is_ussd("*102*1#"));
        assert!(!super::is_ussd("0901234567"));
        assert!(!super::is_ussd("*1"));
        assert!(super::apn_for("45205").is_some());
        assert!(super::apn_for("45204").is_some());
    }
}
