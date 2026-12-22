//! Multi-touch 3-finger swipe-down screenshot detector + Wake-on-LAN helper.

/// Tracks active touch slots to detect a deliberate 3-finger downward swipe.
#[derive(Clone, Default)]
pub struct ThreeFingerSwipe {
    /// Active slots: (slot_id, start_x, start_y, cur_x, cur_y)
    slots: Vec<(i32, f32, f32, f32, f32)>,
    fired_this_gesture: bool,
    last_fire_ms: u64,
    started: u64,
}

impl ThreeFingerSwipe {
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            fired_this_gesture: false,
            last_fire_ms: 0,
            started: 0,
        }
    }

    /// Feed a raw touch event: kind 0 = down, 1 = move, 2 = up/cancel.
    /// Returns `true` exactly once when a 3-finger downward swipe is recognized.
    pub fn on_touch(&mut self, kind: i32, slot: i32, x: f32, y: f32, now_ms: u64) -> bool {
        match kind {
            0 => {
                if let Some(e) = self.slots.iter_mut().find(|e| e.0 == slot) {
                    *e = (slot, x, y, x, y);
                } else {
                    self.slots.push((slot, x, y, x, y));
                }
                // Reset baseline once the 3rd finger lands so initial stagger does not skew dy
                if self.slots.len() > 3 { self.fired_this_gesture = true; }
                if self.slots.len() == 3 {
                    self.started = now_ms;
                    for e in &mut self.slots {
                        e.1 = e.3;
                        e.2 = e.4;
                    }
                }
                false
            }
            1 => {
                if let Some(e) = self.slots.iter_mut().find(|e| e.0 == slot) {
                    e.3 = x;
                    e.4 = y;
                }
                if self.fired_this_gesture || self.slots.len() != 3 {
                    return false;
                }
                if !(50..=800).contains(&now_ms.saturating_sub(self.started)) ||
                    (self.last_fire_ms > 0 && now_ms.saturating_sub(self.last_fire_ms) < 1800) {
                    return false;
                }
                let mut sum_dy = 0.0f32;
                let mut sum_dx = 0.0f32;
                let mut all_down = true;
                for (i, &(_, sx, sy, cx, cy)) in self.slots.iter().enumerate() {
                    if self.slots[..i].iter().any(|e| (e.1 - sx).abs() < 18.0) { return false; }
                    let dy = cy - sy;
                    if dy < 75.0 || (cx - sx).abs() > dy * 0.6 {
                        all_down = false;
                    }
                    sum_dy += dy;
                    sum_dx += cx - sx;
                }
                let avg_dy = sum_dy / 3.0;
                let avg_dx = (sum_dx / 3.0).abs();
                if all_down && avg_dy >= 100.0 && avg_dx < avg_dy * 0.6 {
                    self.fired_this_gesture = true;
                    self.last_fire_ms = now_ms;
                    return true;
                }
                false
            }
            2 => {
                self.slots.retain(|e| e.0 != slot);
                if self.slots.is_empty() {
                    self.fired_this_gesture = false;
                }
                false
            }
            _ => false,
        }
    }
}

/// Parse a MAC address ("AA:BB:CC:DD:EE:FF" or "AA-BB-CC-DD-EE-FF") into 6 bytes.
pub fn parse_mac(mac: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = mac.trim().split(|c| c == ':' || c == '-').filter(|s| !s.is_empty()).collect();
    if parts.len() != 6 {
        return Err("Invalid MAC address (use AA:BB:CC:DD:EE:FF)".into());
    }
    let mut out = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        out[i] = u8::from_str_radix(p, 16).map_err(|_| "Invalid hex byte in MAC address".to_string())?;
    }
    Ok(out)
}

/// Build a standard 102-byte Wake-on-LAN magic packet (6x 0xFF + 16x MAC).
pub fn wol_packet(mac: &str) -> Result<[u8; 102], String> {
    let bytes = parse_mac(mac)?;
    let mut pkt = [0u8; 102];
    pkt[0..6].fill(0xff);
    for i in 0..16 {
        pkt[6 + i * 6..12 + i * 6].copy_from_slice(&bytes);
    }
    Ok(pkt)
}

/// Broadcast a Wake-on-LAN magic packet to wake a PC on the local LAN.
#[cfg(not(target_arch = "wasm32"))]
pub fn send_wol(mac: &str) -> Result<(), String> {
    let pkt = wol_packet(mac)?;
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_broadcast(true).map_err(|e| e.to_string())?;
    sock.send_to(&pkt, "255.255.255.255:9").map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(target_arch = "wasm32")]
pub fn send_wol(mac: &str) -> Result<(), String> {
    let _ = wol_packet(mac)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_finger_swipe_down_triggers_once() {
        let mut s = ThreeFingerSwipe::new();
        assert!(!s.on_touch(0, 0, 100.0, 100.0, 1000));
        assert!(!s.on_touch(0, 1, 200.0, 100.0, 1005));
        assert!(!s.on_touch(0, 2, 300.0, 100.0, 1010));
        assert!(!s.on_touch(1, 0, 102.0, 150.0, 1040));
        assert!(!s.on_touch(1, 1, 202.0, 150.0, 1040));
        assert!(!s.on_touch(1, 2, 302.0, 150.0, 1040));
        assert!(!s.on_touch(1, 0, 105.0, 205.0, 1080));
        assert!(!s.on_touch(1, 1, 205.0, 205.0, 1080));
        assert!(s.on_touch(1, 2, 305.0, 205.0, 1080));
        // Does not fire again during the same gesture
        assert!(!s.on_touch(1, 0, 105.0, 260.0, 1100));
        // Release all fingers
        s.on_touch(2, 0, 105.0, 260.0, 1120);
        s.on_touch(2, 1, 205.0, 260.0, 1120);
        s.on_touch(2, 2, 305.0, 260.0, 1120);
    }

    #[test]
    fn two_fingers_or_horizontal_swipe_does_not_trigger() {
        let mut s = ThreeFingerSwipe::new();
        s.on_touch(0, 0, 100.0, 100.0, 1000);
        s.on_touch(0, 1, 200.0, 100.0, 1005);
        assert!(!s.on_touch(1, 0, 100.0, 300.0, 1050));
        assert!(!s.on_touch(1, 1, 200.0, 300.0, 1050));
        s.on_touch(0, 2, 300.0, 100.0, 1060);
        // Horizontal drag
        s.on_touch(1, 0, 300.0, 160.0, 1100);
        s.on_touch(1, 1, 400.0, 160.0, 1100);
        assert!(!s.on_touch(1, 2, 500.0, 160.0, 1100));
    }

    #[test]
    fn wol_magic_packet_layout() {
        let pkt = wol_packet("aa:bb:cc:dd:ee:ff").unwrap();
        assert_eq!(&pkt[0..6], &[0xff; 6]);
        assert_eq!(&pkt[6..12], &[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
        assert_eq!(&pkt[96..102], &[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
        assert!(wol_packet("bad-mac").is_err());
    }
}
