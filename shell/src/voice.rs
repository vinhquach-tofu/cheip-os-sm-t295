//! Call audio. The modem hands the call to the ADSP (CS-Voice on MSM8226/Lumia
//! or VoiceMMode1 on SDM429/SM-T295); q6voice routes it to the codec
//! (SLIMBUS_0 on Lumia, PRI_MI2S_RX / TERT_MI2S_TX + AW87319 on SM-T295).
//! The voice front end only runs while its PCM is open, so cheip-voice holds
//! the playback and capture streams open for the length of the call.

use std::process::{Child, Command};
use std::sync::Mutex;

static HOLDER: Mutex<Option<Child>> = Mutex::new(None);

// --- Legacy Lumia (MSM8226 / SLIMBUS_0 / CS-Voice) ---
const COMMON_CS: &[(&str, &str)] = &[
    ("SLIMBUS_0_RX Voice Mixer CS-Voice", "1"),
    ("CS-Voice Capture Mixer SLIMBUS_0_TX", "1"),
    ("SLIM RX1 MUX", "AIF1_PB"),
    ("SLIM RX2 MUX", "AIF1_PB"),
    ("AIF1_CAP Mixer SLIM TX1", "1"),
    ("AIF1_CAP Mixer SLIM TX2", "1"),
    ("SLIM TX1 MUX", "DEC1"),
    ("SLIM TX2 MUX", "DEC2"),
    ("RX1 Digital Volume", "84"),
    ("RX2 Digital Volume", "84"),
    ("DEC1 Volume", "84"),
    ("DEC2 Volume", "84"),
    ("ADC1 Volume", "6"),
];

const MIC_ON_CS: &[(&str, &str)] = &[("DEC1 MUX", "ADC1"), ("DEC2 MUX", "ADC1")];
const MIC_OFF_CS: &[(&str, &str)] = &[("DEC1 MUX", "ZERO"), ("DEC2 MUX", "ZERO")];

const EARPIECE_ON_CS: &[(&str, &str)] = &[
    ("RX1 MIX1 INP1", "RX1"),
    ("RX1 MIX1 INP2", "RX2"),
    ("CLASS_H_DSM MUX", "RX_HPHL"),
    ("DAC1 Switch", "1"),
];
const EARPIECE_OFF_CS: &[(&str, &str)] = &[("DAC1 Switch", "0"), ("RX1 MIX1 INP1", "ZERO"), ("RX1 MIX1 INP2", "ZERO")];

const SPEAKER_ON_CS: &[(&str, &str)] = &[
    ("RX3 MIX1 INP1", "RX1"),
    ("RX3 MIX1 INP2", "RX2"),
    ("RX3 Digital Volume", "84"),
    ("CLASS_H_DSM MUX", "RX_SPKR"),
    ("SPK DRV Volume", "7"),
    ("SPK DAC Switch", "1"),
];
const SPEAKER_OFF_CS: &[(&str, &str)] = &[("SPK DAC Switch", "0"), ("RX3 MIX1 INP1", "ZERO"), ("RX3 MIX1 INP2", "ZERO")];

const STOP_CS: &[(&str, &str)] = &[
    ("SLIMBUS_0_RX Voice Mixer CS-Voice", "0"),
    ("CS-Voice Capture Mixer SLIMBUS_0_TX", "0"),
];

// --- SM-T295 / SDM429 (QDSP6 PRI_MI2S_RX + TERT_MI2S_TX + AW87319 / VoiceMMode1) ---
const COMMON_MM1: &[(&str, &str)] = &[
    ("PRI_MI2S_RX Voice Mixer VoiceMMode1", "1"),
    ("VoiceMMode1 Capture Mixer TERT_MI2S_TX", "1"),
    ("RX1 MIX1 INP1", "RX1"),
    ("RX2 MIX1 INP1", "RX2"),
    ("RDAC2 MUX", "RX2"),
    ("HPHL", "Switch"),
    ("HPHR", "Switch"),
    ("RX1 Digital Volume", "84"),
    ("RX2 Digital Volume", "84"),
    ("ADC1 Volume", "6"),
];

const MIC_ON_MM1: &[(&str, &str)] = &[("DEC1 MUX", "ADC1")];
const MIC_OFF_MM1: &[(&str, &str)] = &[("DEC1 MUX", "ZERO")];

const SPEAKER_ON_MM1: &[(&str, &str)] = &[
    ("Speaker Amp Left Mode", "Speaker"),
    ("Speaker Amp Right Mode", "Speaker"),
    ("Headphones Switch", "off"),
    ("Speaker Switch", "on"),
];

const RECEIVER_ON_MM1: &[(&str, &str)] = &[
    ("Speaker Amp Left Mode", "Receiver"),
    ("Speaker Amp Right Mode", "Receiver"),
    ("Headphones Switch", "off"),
    ("Speaker Switch", "on"),
];

const STOP_MM1: &[(&str, &str)] = &[
    ("PRI_MI2S_RX Voice Mixer VoiceMMode1", "0"),
    ("VoiceMMode1 Capture Mixer TERT_MI2S_TX", "0"),
    ("Speaker Amp Left Mode", "Speaker"),
    ("Speaker Amp Right Mode", "Speaker"),
    ("Speaker Switch", "on"),
    ("DEC1 MUX", "ADC1"),
];

/// Card, device, and whether it uses VoiceMMode1 (true) vs CS-Voice (false).
fn voice_pcm_kind(list: &str) -> Option<(u32, u32, bool)> {
    let line = list.lines().find(|l| {
        let low = l.to_lowercase();
        low.contains("voicemmode1") || low.contains("cs-voice")
    })?;
    let is_mm1 = line.to_lowercase().contains("voicemmode1");
    let (c, d) = line.split(':').next()?.trim().split_once('-')?;
    Some((c.parse().ok()?, d.parse().ok()?, is_mm1))
}

/// Card and device of the voice front end, from /proc/asound/pcm
/// ("00-04: CS-Voice (*) :  : playback 1 : capture 1" or "00-03: VoiceMMode1 ...")
pub fn voice_pcm(list: &str) -> Option<(u32, u32)> {
    let (c, d, _) = voice_pcm_kind(list)?;
    Some((c, d))
}

fn cset(card: u32, list: &[(&str, &str)]) {
    // one amixer for the whole list (stdin batch), so a route change is quick
    let mut script = String::new();
    for (name, val) in list {
        script.push_str(&format!("cset name='{name}' {val}\n"));
    }
    if let Ok(mut child) = Command::new("amixer")
        .args(["-q", "-c", &card.to_string(), "-s"])
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(script.as_bytes());
        }
        let _ = child.wait();
    }
}

fn pcm() -> Option<(u32, u32, bool)> {
    voice_pcm_kind(&std::fs::read_to_string("/proc/asound/pcm").ok()?)
}

/// Call audio on, through the earpiece/receiver or loudspeaker. Safe to call again.
pub fn start(speaker: bool) {
    let Some((card, dev, is_mm1)) = pcm() else { return };
    let mut h = HOLDER.lock().unwrap();
    if let Some(c) = h.as_mut() {
        if matches!(c.try_wait(), Ok(None)) {
            drop(h);
            route(speaker);
            return;
        }
    }
    if is_mm1 {
        cset(card, COMMON_MM1);
        cset(card, MIC_ON_MM1);
        cset(card, if speaker { SPEAKER_ON_MM1 } else { RECEIVER_ON_MM1 });
    } else {
        cset(card, COMMON_CS);
        cset(card, MIC_ON_CS);
        cset(card, if speaker { EARPIECE_OFF_CS } else { SPEAKER_OFF_CS });
        cset(card, if speaker { SPEAKER_ON_CS } else { EARPIECE_ON_CS });
    }
    *h = Command::new("/usr/libexec/cheip-voice").arg(format!("hw:{card},{dev}")).spawn().ok();
}

/// Earpiece/receiver or loudspeaker during the call
pub fn route(speaker: bool) {
    let Some((card, _, is_mm1)) = pcm() else { return };
    if is_mm1 {
        // Ignore post-hangup set_speaker(false) after stop() already restored HiFi Speaker mode
        if HOLDER.lock().unwrap().is_none() {
            return;
        }
        cset(card, if speaker { SPEAKER_ON_MM1 } else { RECEIVER_ON_MM1 });
    } else if speaker {
        cset(card, EARPIECE_OFF_CS);
        cset(card, SPEAKER_ON_CS);
    } else {
        cset(card, SPEAKER_OFF_CS);
        cset(card, EARPIECE_ON_CS);
    }
}

pub fn mute(on: bool) {
    let Some((card, _, is_mm1)) = pcm() else { return };
    if is_mm1 {
        cset(card, if on { MIC_OFF_MM1 } else { MIC_ON_MM1 });
    } else {
        cset(card, if on { MIC_OFF_CS } else { MIC_ON_CS });
    }
}

pub fn stop() {
    if let Some(mut c) = HOLDER.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    let Some((card, _, is_mm1)) = pcm() else { return };
    if is_mm1 {
        cset(card, STOP_MM1);
        // Hand the codec back to HiFi playback: restore the speaker (RX3 /
        // SPK DAC) or headphone (HPHL/HPHR) route for the current jack state.
        crate::system::sm_t295_route(true);
    } else {
        cset(card, STOP_CS);
        cset(card, EARPIECE_OFF_CS);
        cset(card, SPEAKER_OFF_CS);
        cset(card, MIC_OFF_CS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_voice_pcm() {
        let l = "00-00: MultiMedia1 (*) :  : playback 1\n00-01: MultiMedia2 (*) :  : capture 1\n00-04: CS-Voice (*) :  : playback 1 : capture 1\n";
        assert_eq!(voice_pcm(l), Some((0, 4)));
        assert_eq!(voice_pcm_kind(l), Some((0, 4, false)));
        let mm1 = "00-00: MultiMedia1 (*) :  : playback 1\n00-03: VOICEMMODE1 (*) :  : playback 1 : capture 1\n";
        assert_eq!(voice_pcm(mm1), Some((0, 3)));
        assert_eq!(voice_pcm_kind(mm1), Some((0, 3, true)));
        assert_eq!(voice_pcm("00-00: MultiMedia1 (*) :  : playback 1\n"), None);
    }
}
