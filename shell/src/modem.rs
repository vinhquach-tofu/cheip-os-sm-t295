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
    let raw_op = get("modem.3gpp.operator-name");
    let operator = {
        let parts: Vec<&str> = raw_op.split_whitespace().collect();
        if parts.len() == 2 && parts[0].eq_ignore_ascii_case(parts[1]) {
            parts[0].to_string()
        } else {
            raw_op
        }
    };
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

/// Send a 3GPP USSD code (e.g. `*101#`) and return the operator reply text
pub fn ussd(code: &str) -> Result<String, String> {
    static SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _session = SESSION.try_lock().map_err(|_| "A USSD request is already in progress")?;
    if !is_ussd(code) { return Err("Invalid USSD code".into()); }
    if crate::radios::blocked() || !status().registered() { return Err("Wait for the SIM to register on a network".into()); }
    let state = mmcli(&["-m", "any", "-K", "--3gpp-ussd-status"]).ok_or("USSD is unavailable on this modem")?;
    match parse_kv(&state).get("modem.3gpp.ussd.status").map(String::as_str) {
        Some("idle") => (),
        Some("active" | "user-response") => return Err("A USSD session is already active".into()),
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
        return Err(if stderr.is_empty() { "USSD request failed".into() } else { stderr });
    }
    ussd_reply(&stdout).map(String::from).ok_or_else(|| "Request sent without a network reply".into())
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
