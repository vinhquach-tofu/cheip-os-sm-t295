//! Tasti fisici del telefono (volume e accensione) letti da evdev,
//! in un thread: i Lumia li espongono come gpio-keys o pm8941-pwrkey.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    VolumeUp,
    VolumeDown,
    Power,
    PowerLong,
    /// Power and volume down together: a screenshot
    Screenshot,
    /// Hardware Home key (KEY_HOME): back to the home screen
    Home,
    /// Hardware Back key (KEY_BACK): one step back, as the back gesture
    Back,
    /// Hardware Menu / recent apps key (KEY_MENU, KEY_APPSELECT): the app
    /// switcher, as the recents button
    Recents,
    /// Hold Volume Up while screen is off: skip to next track
    MediaNext,
    /// Hold Volume Down while screen is off: skip to previous track
    MediaPrev,
    /// Volume Up + Volume Down together: unlock Touch Lock
    TouchUnlock,
}

/// Power / volume held state (keys sit on input devices; combos need shared atomics)
static POWER_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static VOLDOWN_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static VOLUP_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Shared shell state flags read by the evdev key listener thread (0 overhead)
pub static SCREEN_IS_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static TOUCH_LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static VOL_SKIP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Hold press IDs for Volume Up/Down skip-track while screen is off (bit 31 = consumed)
static VOLUP_HELD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static VOLDOWN_HELD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The power press under way: its id, bit 31 once it is used (long press or
/// screenshot) so its release is not a short press too
static POWER_HELD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// When a Power wake was last dispatched from any source (evdev press, orphan
/// release or /run/cheip-wake-now): the same physical press is seen by both
/// evdev and cheip-sleep's wake flag, and a duplicate would be read by the
/// controller as a quick second press (camera shortcut) or toggle the screen
/// straight back off.
static LAST_WAKE_POWER_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const WAKE_POWER_DEBOUNCE_MS: u64 = 800;

/// True once per wake press across all wake sources; false for a duplicate
/// from another source within `WAKE_POWER_DEBOUNCE_MS`.
fn wake_power_allowed() -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let now = mono_ms();
    LAST_WAKE_POWER_MS.fetch_update(Relaxed, Relaxed, |last| {
        (last == 0 || now.saturating_sub(last) >= WAKE_POWER_DEBOUNCE_MS).then_some(now)
    }).is_ok()
}

/// Seconds since the epoch of the last touch or key (screen timeout)
pub static LAST_ACTIVITY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Seconds since the shell started, on a monotonic clock: setting the date or
/// time must not look like hours of inactivity and turn the screen off
pub fn mono_secs() -> u64 {
    static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(web_time::Instant::now).elapsed().as_secs() + 1
}

/// Milliseconds on the same clock (double presses)
pub fn mono_ms() -> u64 {
    static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(web_time::Instant::now).elapsed().as_millis() as u64 + 1
}

pub fn touch_activity() {
    LAST_ACTIVITY.store(mono_secs(), std::sync::atomic::Ordering::Relaxed);
}

#[cfg(feature = "native")]
pub fn listen<F: Fn(Key) + Send + Sync + Clone + 'static>(on_key: F) {
    use crate::evdev_lite::{enumerate, EV_KEY, KEY_APPSELECT, KEY_BACK, KEY_HOME, KEY_MENU, KEY_POWER, KEY_VOLUMEDOWN, KEY_VOLUMEUP};
    touch_activity();
    // Fallback wake watcher for cheip-sleep: if pm8941_pwrkey woke the kernel
    // from s2idle while userspace was frozen and missed the evdev key event,
    // cheip-sleep touches /run/cheip-wake-now so the first Power press always wakes.
    {
        let on_key = on_key.clone();
        let _ = std::thread::Builder::new().name("wake-watch".into()).spawn(move || {
            let flag = std::path::Path::new("/run/cheip-wake-now");
            let mut fired = false;
            loop {
                let off = SCREEN_IS_OFF.load(std::sync::atomic::Ordering::SeqCst);
                if off && flag.exists() {
                    // Latch first: one flag is one wake attempt, even if the
                    // debounce below rejects it because evdev already woke us.
                    let was = fired;
                    fired = true;
                    if !was && wake_power_allowed() {
                        touch_activity();
                        on_key(Key::Power);
                    }
                } else if !flag.exists() {
                    fired = false;
                }
                // Poll briskly while the screen is off so a missed evdev
                // wake is picked up while the Power press is still fresh;
                // idle slowly while awake.
                std::thread::sleep(std::time::Duration::from_millis(if off { 60 } else { 500 }));
            }
        });
    }
    for mut dev in enumerate() {
        if !(dev.has_key(KEY_VOLUMEUP) || dev.has_key(KEY_VOLUMEDOWN) || dev.has_key(KEY_POWER) || dev.has_key(KEY_HOME) || dev.has_key(KEY_BACK) || dev.has_key(KEY_MENU) || dev.has_key(KEY_APPSELECT)) {
            // Touchscreen and the rest: only note that the user is there
            let _ = std::thread::Builder::new().name("touch-watch".into()).spawn(move || loop {
                if dev.read_events().is_err() {
                    return;
                }
                touch_activity();
            });
            continue;
        }
        let on_key = on_key.clone();
        // Power: short press on release, long press after 600 ms held
        let held = &POWER_HELD;
        let _ = std::thread::Builder::new().name("keys".into()).spawn(move || loop {
            let Ok(events) = dev.read_events() else { return };
            for ev in events {
                if ev.kind != EV_KEY {
                    continue;
                }
                touch_activity();
                // Kernel key-repeat of Power is never a user action: pressing
                // Power longer must not produce a second short/quick press.
                if ev.code == KEY_POWER && ev.value == 2 {
                    continue;
                }
                if ev.code == KEY_POWER {
                    use std::sync::atomic::Ordering::SeqCst;
                    if ev.value == 1 {
                        POWER_DOWN.store(true, SeqCst);
                        let id = (held.fetch_add(1, SeqCst) + 1) & 0x7fff_ffff;
                        // Screen off: wake immediately on press-down so s2idle resume lag
                        // (>600 ms on pm8941_pwrkey) can never misfire PowerLong or drop wake.
                        if SCREEN_IS_OFF.load(SeqCst) {
                            held.store(id | 0x8000_0000, SeqCst);
                            if wake_power_allowed() {
                                on_key(Key::Power);
                            }
                            continue;
                        }
                        held.store(id, SeqCst);
                        if VOLDOWN_DOWN.load(SeqCst) {
                            held.store(id | 0x8000_0000, SeqCst);
                            on_key(Key::Screenshot);
                            continue;
                        }
                        let on_key = on_key.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(600));
                            // Still the same press, physically held, and the
                            // screen is on (not a wake from s2idle whose
                            // timer was frozen across suspend): long press.
                            if POWER_DOWN.load(SeqCst)
                                && !SCREEN_IS_OFF.load(SeqCst)
                                && held.compare_exchange(id, id | 0x8000_0000, SeqCst, SeqCst).is_ok()
                            {
                                on_key(Key::PowerLong);
                            }
                        });
                    } else if ev.value == 0 {
                        let was_down = POWER_DOWN.swap(false, SeqCst);
                        let v = held.load(SeqCst);
                        if !was_down && SCREEN_IS_OFF.load(SeqCst) {
                            // Orphan release after key-down occurred while kernel was waking from s2idle
                            held.store((v + 1) & 0x7fff_ffff, SeqCst);
                            if wake_power_allowed() {
                                on_key(Key::Power);
                            }
                        } else if was_down && v & 0x8000_0000 == 0 {
                            // Released before 600 ms: short press. Bump so the timer sees a new id
                            held.store((v + 1) & 0x7fff_ffff, SeqCst);
                            on_key(Key::Power);
                        } else {
                            held.store((v + 1) & 0x7fff_ffff, SeqCst);
                        }
                    }
                    continue;
                }
                if ev.code == KEY_VOLUMEDOWN || ev.code == KEY_VOLUMEUP {
                    use std::sync::atomic::Ordering::SeqCst;
                    let is_up = ev.code == KEY_VOLUMEUP;
                    if is_up {
                        VOLUP_DOWN.store(ev.value != 0, SeqCst);
                    } else {
                        VOLDOWN_DOWN.store(ev.value != 0, SeqCst);
                    }
                    // Vol+ & Vol- together unlocks Touch Lock cleanly
                    if ev.value == 1 && TOUCH_LOCKED.load(SeqCst) && VOLUP_DOWN.load(SeqCst) && VOLDOWN_DOWN.load(SeqCst) {
                        VOLUP_HELD.fetch_or(0x8000_0000, SeqCst);
                        VOLDOWN_HELD.fetch_or(0x8000_0000, SeqCst);
                        on_key(Key::TouchUnlock);
                        continue;
                    }
                    if !is_up {
                        if ev.value == 1 && POWER_DOWN.load(SeqCst) {
                            POWER_HELD.fetch_or(0x8000_0000, SeqCst);
                            on_key(Key::Screenshot);
                            continue;
                        }
                        if ev.value == 2 && POWER_DOWN.load(SeqCst) {
                            continue;
                        }
                    }
                    // Hold Volume Up/Down while screen is off: skip next/previous music track
                    let vheld = if is_up { &VOLUP_HELD } else { &VOLDOWN_HELD };
                    if SCREEN_IS_OFF.load(SeqCst) && VOL_SKIP_ON.load(SeqCst) && !POWER_DOWN.load(SeqCst) {
                        if ev.value == 1 {
                            let id = (vheld.fetch_add(1, SeqCst) + 1) & 0x7fff_ffff;
                            vheld.store(id, SeqCst);
                            let on_key = on_key.clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(std::time::Duration::from_millis(450));
                                let still_down = if is_up { VOLUP_DOWN.load(SeqCst) } else { VOLDOWN_DOWN.load(SeqCst) };
                                if still_down
                                    && SCREEN_IS_OFF.load(SeqCst)
                                    && vheld.compare_exchange(id, id | 0x8000_0000, SeqCst, SeqCst).is_ok()
                                {
                                    on_key(if is_up { Key::MediaNext } else { Key::MediaPrev });
                                }
                            });
                            continue;
                        } else if ev.value == 0 {
                            let v = vheld.load(SeqCst);
                            vheld.store((v + 1) & 0x7fff_ffff, SeqCst);
                            if v & 0x8000_0000 == 0 {
                                on_key(if is_up { Key::VolumeUp } else { Key::VolumeDown });
                            }
                            continue;
                        } else {
                            // Suppress kernel key-repeat while waiting for 450ms hold
                            continue;
                        }
                    } else if ev.value == 0 {
                        // Invalidate any pending hold if screen turned on before key release
                        let v = vheld.load(SeqCst);
                        vheld.store((v + 1) & 0x7fff_ffff, SeqCst);
                    }
                }
                // Solo la pressione (1) e la ripetizione (2), non il rilascio
                if ev.value == 0 {
                    continue;
                }
                match ev.code {
                    KEY_VOLUMEUP => on_key(Key::VolumeUp),
                    KEY_VOLUMEDOWN => on_key(Key::VolumeDown),
                    KEY_HOME if ev.value == 1 => on_key(Key::Home),
                    KEY_BACK if ev.value == 1 => on_key(Key::Back),
                    KEY_MENU | KEY_APPSELECT if ev.value == 1 => on_key(Key::Recents),
                    _ => {}
                }
            }
        });
    }
}

#[cfg(not(feature = "native"))]
pub fn listen<F: Fn(Key) + Send + Sync + Clone + 'static>(_on_key: F) {}
