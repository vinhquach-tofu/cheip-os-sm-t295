//! NetworkManager profile operations. The SSID is display data, not a
//! connection identifier. Only an explicit user action reads a sharing key.
use crate::radios::{blocked, nm};
use crate::system::{self, WifiNet};
use std::io::Write;
use std::net::Ipv4Addr;
use std::process::{Command, Stdio};

#[derive(Clone, Default)]
pub struct Profile {
    pub id: String,
    pub ssid: String,
    pub active: bool,
    pub security: String,
    pub auto: bool,
    pub manual: bool,
    pub address: String,
    pub gateway: String,
    pub dns: String,
    pub mac: String,
    pub band: String,
    pub proxy: String,
}

fn parse(id: &str, active: bool, text: &str) -> Option<Profile> {
    let values: std::collections::HashMap<_, _> = text.lines().filter_map(|l| l.split_once(':')).collect();
    let get = |k: &str| values.get(k).copied().filter(|s| *s != "--").unwrap_or("");
    let ssid = get("802-11-wireless.ssid");
    if ssid.is_empty() || get("802-11-wireless.mode") != "infrastructure" { return None; }
    Some(Profile {
        id: id.into(), ssid: ssid.into(), active,
        security: get("802-11-wireless-security.key-mgmt").into(),
        auto: get("connection.autoconnect") == "yes",
        manual: get("ipv4.method") == "manual",
        address: get("ipv4.addresses").into(), gateway: get("ipv4.gateway").into(), dns: get("ipv4.dns").into(),
        mac: get("802-11-wireless.cloned-mac-address").into(), band: get("802-11-wireless.band").into(),
        proxy: get("proxy.pac-url").into(),
    })
}

pub fn profiles() -> Vec<Profile> {
    const FIELDS: &str = "connection.autoconnect,802-11-wireless.mode,802-11-wireless.ssid,802-11-wireless-security.key-mgmt,ipv4.method,ipv4.addresses,ipv4.gateway,ipv4.dns,802-11-wireless.cloned-mac-address,802-11-wireless.band,proxy.pac-url";
    let mut out = Vec::new();
    let rows = nm(&["-t", "-f", "UUID,TYPE,ACTIVE", "con", "show"]).unwrap_or_default();
    for line in rows.lines() {
        let mut row = line.split(':');
        let Some(id) = row.next() else { continue };
        if row.next() != Some("802-11-wireless") { continue; }
        if let Some(text) = nm(&["-t", "-e", "no", "-f", FIELDS, "con", "show", "uuid", id]) {
            if let Some(p) = parse(id, row.next() == Some("yes"), &text) { out.push(p); }
        }
    }
    out.sort_by_key(|p| (!p.active, !p.auto));
    out
}

pub fn merge(nets: Vec<WifiNet>, mut saved: Vec<Profile>) -> Vec<(WifiNet, Profile)> {
    let mut rows = Vec::new();
    for net in nets {
        let profile = saved.iter().position(|p| p.ssid == net.ssid && p.security.is_empty() != net.secure)
            .map(|i| saved.remove(i)).unwrap_or_default();
        rows.push((net, profile));
    }
    for p in saved {
        rows.push((WifiNet { ssid: p.ssid.clone(), secure: !p.security.is_empty(), signal: -1, active: p.active }, p));
    }
    rows
}

fn new_psk(ssid: &str, password: &str) -> Result<(), &'static str> {
    if !(8..=63).contains(&password.len()) && !(password.len() == 64 && password.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err("Use an 8–63 byte passphrase or a 64-digit hexadecimal key");
    }
    let mut cmd = Command::new("doas");
    cmd.args(["-n", "/usr/libexec/cheip/cheip-helper", "wifi-connect"]);
    #[cfg(unix)]
    if unsafe { libc::geteuid() } == 0 {
        cmd = Command::new("/usr/libexec/cheip/cheip-helper");
        cmd.arg("wifi-connect");
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|_| "Wi-Fi helper unavailable")?;
    if let Some(mut input) = child.stdin.take() { let _ = writeln!(input, "{ssid}\n{password}"); }
    if child.wait().is_ok_and(|s| s.success()) { Ok(()) } else { Err("Could not join. Check the password and signal.") }
}

pub fn connect(ssid: &str, id: &str, password: &str, secure: bool) -> Result<(), &'static str> {
    if blocked() || !system::wifi_on() { return Err("Wi-Fi is off"); }
    if ssid.is_empty() || ssid.len() > 32 || ssid.contains(['\n', '\r', '\0']) || password.contains(['\n', '\r', '\0']) {
        return Err("Invalid network name or password");
    }
    let saved = profiles();
    let prior = saved.iter().find(|p| p.active);
    if !id.is_empty() && !saved.iter().any(|p| p.id == id && p.ssid == ssid && p.security.is_empty() != secure) {
        return Err("Saved network changed. Refresh and try again.");
    }
    let result = if !password.is_empty() {
        new_psk(ssid, password)
    } else if !id.is_empty() {
        nm(&["-w", "35", "con", "up", "uuid", id]).map(|_| ()).ok_or("Could not join the saved network")
    } else if secure {
        Err("Enter the network password")
    } else {
        nm(&["-w", "35", "dev", "wifi", "connect", ssid]).map(|_| ()).ok_or("Connection failed")
    };
    if result.is_err() && !blocked() && system::wifi_on() && !system::wifi_connected() {
        if let Some(p) = prior { nm(&["-w", "0", "con", "up", "uuid", &p.id]); }
    }
    if result.is_ok() && !password.is_empty() && !id.is_empty() {
        // Preserve the old profile as a manual fallback until explicitly forgotten.
        nm(&["con", "modify", "uuid", id, "connection.autoconnect", "no"]);
    }
    result
}

fn valid_cidr(s: &str) -> bool {
    s.split_once('/').is_some_and(|(ip, n)| ip.parse::<Ipv4Addr>().is_ok() && n.parse::<u8>().is_ok_and(|x| x <= 32))
}

fn validate(p: &Profile) -> Result<(), &'static str> {
    if p.manual && (!valid_cidr(p.address.trim()) || (!p.gateway.trim().is_empty() && p.gateway.trim().parse::<Ipv4Addr>().is_err())) {
        return Err("Enter an IPv4 address with prefix and a valid gateway");
    }
    if p.dns.split([',', ' ']).filter(|s| !s.is_empty()).any(|s| s.parse::<Ipv4Addr>().is_err()) {
        return Err("Enter IPv4 DNS servers separated by commas");
    }
    if !p.proxy.is_empty() && !url::Url::parse(&p.proxy).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some()) {
        return Err("Enter an HTTP or HTTPS proxy configuration URL");
    }
    if !matches!(p.band.as_str(), "" | "bg" | "a") { return Err("Unsupported band"); }
    if !matches!(p.mac.as_str(), "" | "permanent" | "random" | "stable" | "preserve" | "stable-ssid")
        && !(p.mac.split(':').count() == 6 && p.mac.split(':').all(|s| s.len() == 2 && u8::from_str_radix(s, 16).is_ok())) {
        return Err("Invalid MAC address");
    }
    Ok(())
}

pub fn change(p: &Profile, forget: bool) -> Result<&'static str, &'static str> {
    let old = profiles().into_iter().find(|saved| saved.id == p.id && saved.ssid == p.ssid).ok_or("Saved network no longer exists")?;
    if forget {
        return nm(&["con", "delete", "uuid", &p.id]).map(|_| "Network forgotten").ok_or("Could not forget the network");
    }
    validate(p)?;
    let mut args = vec!["con", "modify", "uuid", &p.id, "connection.autoconnect", if p.auto { "yes" } else { "no" },
        "wifi.band", &p.band, "wifi.cloned-mac-address", &p.mac,
        "ipv4.method", if p.manual { "manual" } else { "auto" }, "ipv4.addresses", if p.manual { p.address.trim() } else { "" },
        "ipv4.gateway", if p.manual { p.gateway.trim() } else { "" }, "ipv4.dns", p.dns.trim()];
    if old.proxy != p.proxy { args.extend(["proxy.method", if p.proxy.is_empty() { "none" } else { "auto" }, "proxy.pac-url", p.proxy.as_str()]); }
    nm(&args).ok_or("NetworkManager rejected these settings")?;
    Ok("Saved. Changes apply on the next connection.")
}

fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if matches!(c, '\\' | ';' | ',' | ':' | '"') { out.push('\\'); }
        out.push(c);
    }
    out
}

pub fn share(id: &str) -> Option<(Vec<u8>, u32)> {
    let p = profiles().into_iter().find(|p| p.id == id && p.active)?;
    let auth = match p.security.as_str() { "" => "nopass", "wpa-psk" => "WPA", "sae" => "SAE", _ => return None };
    let pass = if auth == "nopass" { String::new() } else {
        nm(&["-s", "-e", "no", "-g", "802-11-wireless-security.psk", "con", "show", "uuid", id])?
    };
    if auth != "nopass" && pass.is_empty() { return None; }
    let text = format!("WIFI:T:{auth};S:{};P:{};;", escape(&p.ssid), escape(&pass));
    let qr = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let n = qr.width() + 8;
    let mut rgb = vec![255; n * n * 3];
    for y in 0..qr.width() {
        for x in 0..qr.width() {
            if qr[(x, y)] == qrcode::Color::Dark {
                let start = ((y + 4) * n + x + 4) * 3;
                rgb[start..start + 3].fill(0);
            }
        }
    }
    Some((rgb, n as u32))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_security_and_escaped_ssid() {
        let p = parse("saved", false, "802-11-wireless.mode:infrastructure\n802-11-wireless.ssid:a:b\n802-11-wireless-security.key-mgmt:wpa-psk\nconnection.autoconnect:no").unwrap();
        assert!(!p.auto);
        let rows = merge(system::parse_wifi(" :a\\:b:90:--\n :a\\:b:50:WPA2"), vec![p]);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].1.id.is_empty());
        assert_eq!(rows[1].1.id, "saved");
        assert_eq!(escape(r"a:b;c,d\e"), r"a\:b\;c\,d\\e");
    }

    #[test]
    fn validate_before_modification() {
        let mut p = Profile { manual: true, address: "192.0.2.5/24".into(), dns: "192.0.2.1, 192.0.2.2".into(), ..Profile::default() };
        assert!(validate(&p).is_ok());
        p.address = "192.0.2.5/33".into();
        assert!(validate(&p).is_err());
        p.manual = false;
        p.proxy = "file:///invalid".into();
        assert!(validate(&p).is_err());
    }
}
