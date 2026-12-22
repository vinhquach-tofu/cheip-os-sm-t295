//! One recorder worker owns startup, fallback and finalization. Only the
//! renderer snapshot itself has to run on the event loop.

use crate::controller::{push_toggles, shared, toast, ui_handle};
use crate::{AppWindow, Shell, Sys};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static RECORDING: AtomicBool = AtomicBool::new(false);
static WORKER: AtomicBool = AtomicBool::new(false);
thread_local! {
    static TICK: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

pub fn is_recording() -> bool { RECORDING.load(Ordering::Acquire) }
pub fn busy() -> bool { is_recording() || WORKER.load(Ordering::Acquire) }

fn sync_ui(ui: &AppWindow) {
    let on = is_recording();
    let sys = ui.global::<Sys>();
    sys.set_recording(on);
    if !on {
        TICK.with(|t| t.borrow_mut().take());
        sys.set_rec_elapsed("".into());
    }
    if let Some(st) = shared() {
        if let Ok(mut st) = st.try_borrow_mut() {
            if let Some(t) = st.toggles.iter_mut().find(|t| t.id == "rec") { t.on = on; }
            push_toggles(ui, &st);
        }
    }
}

pub fn stop(ui: &AppWindow) {
    if RECORDING.swap(false, Ordering::AcqRel) { sync_ui(ui); }
}

pub fn toggle(ui: &AppWindow) {
    if is_recording() { stop(ui); return; }
    if busy() { toast(ui, "Finishing screen recording"); return; }
    #[cfg(feature = "native")]
    if crate::ctl_camera::video_busy() {
        toast(ui, "Wait for Camera to finish recording or saving");
        return;
    }
    let sh = ui.global::<Shell>();
    if sh.get_screen_off() || sh.get_screen() == crate::ScreenId::Lock { return; }
    sh.set_controls_open(false);
    RECORDING.store(true, Ordering::Release);
    sync_ui(ui);
    let start = crate::keys::mono_secs();
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
        if let Some(ui) = ui_handle() {
            let sh = ui.global::<Shell>();
            if sh.get_screen_off() || sh.get_screen() == crate::ScreenId::Lock { stop(&ui); return; }
            let secs = crate::keys::mono_secs().saturating_sub(start);
            ui.global::<Sys>().set_rec_elapsed(format!("{}:{:02}", secs / 60, secs % 60).into());
        }
    });
    TICK.with(|t| *t.borrow_mut() = Some(timer));
    #[cfg(feature = "native")]
    if shared().is_some_and(|s| s.borrow().live) {
        WORKER.store(true, Ordering::Release);
        std::thread::spawn(|| {
            let path = crate::camera::new_path("Movies", "Recording", "mp4");
            let saved = record(&path) && path.metadata().is_ok_and(|m| m.len() > 0);
            if !saved && path.metadata().is_ok_and(|m| m.len() == 0) { let _ = std::fs::remove_file(path); }
            let _ = slint::invoke_from_event_loop(move || {
                RECORDING.store(false, Ordering::Release);
                WORKER.store(false, Ordering::Release);
                if let Some(ui) = ui_handle() {
                    sync_ui(&ui);
                    if saved {
                        if let Some(st) = shared() { crate::ctl_files::index(&ui, &st, true); }
                        toast(&ui, "Recording saved to Movies");
                    } else { toast(&ui, "Screen recording failed"); }
                }
            });
        });
    }
}

#[cfg(feature = "native")]
fn record(path: &std::path::Path) -> bool {
    use crate::system::{helper, helper_out};
    let running = || helper_out(&["rec", "status"]).is_some_and(|s| s.trim() == "running");
    if !is_recording() || running() { return false; }
    if helper(&["rec", "start", &path.to_string_lossy()]) {
        let mut checks = 0;
        while is_recording() {
            std::thread::sleep(Duration::from_millis(150));
            checks += 1;
            if checks % 8 == 0 && !running() { break; }
        }
        // Stop/reap the helper before touching the output or starting fallback.
        if !helper(&["rec", "stop"]) { return false; }
        if !is_recording() || checks > 8 { return valid_video(path); }
        if valid_video(path) { return false; }
        if path.exists() && std::fs::remove_file(path).is_err() { return false; }
    }
    snapshot_pipe(path) && valid_video(path)
}

#[cfg(feature = "native")]
fn valid_video(path: &std::path::Path) -> bool {
    if !path.metadata().is_ok_and(|m| m.len() > 0) { return false; }
    match std::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(path).output() {
        Ok(out) => out.status.success() && out.stdout.starts_with(b"video"),
        Err(_) => false,
    }
}

#[cfg(feature = "native")]
fn snapshot_pipe(path: &std::path::Path) -> bool {
    use std::io::Write;
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;
    let mut child: Option<Child> = None;
    let mut size = (0, 0);
    let mut failed = false;
    while is_recording() {
        let before = Instant::now();
        // Ask for one frame only after the previous write completed. A slow
        // encoder cannot fill a queue with full-resolution display copies.
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        if slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            let sh = ui.global::<Shell>();
            if !is_recording() || sh.get_screen_off() || sh.get_screen() == crate::ScreenId::Lock { return; }
            if let Ok(frame) = ui.window().take_snapshot() { let _ = tx.try_send(frame); }
        }).is_err() { break; }
        let Ok(frame) = rx.recv_timeout(Duration::from_secs(2)) else { break };
        let dims = (frame.width(), frame.height());
        if child.is_none() {
            size = dims;
            let started = Command::new("ffmpeg").args([
                "-n", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{}x{}", size.0, size.1),
                "-framerate", "8", "-use_wallclock_as_timestamps", "1", "-i", "-", "-filter_threads", "1",
                "-vf", "scale=640:640:force_original_aspect_ratio=decrease:force_divisible_by=2:flags=fast_bilinear,format=yuv420p",
                "-fps_mode", "vfr", "-c:v", "libx264", "-preset", "ultrafast", "-threads", "1",
                "-b:v", "900k", "-maxrate", "1200k", "-bufsize", "1800k",
            ]).arg(path).stdin(Stdio::piped()).stdout(Stdio::null()).spawn();
            let Ok(proc) = started else { return false };
            child = Some(proc);
        }
        // A rotation ends the fixed-size stream instead of corrupting it.
        if dims != size { break; }
        let Some(input) = child.as_mut().and_then(|p| p.stdin.as_mut()) else { failed = true; break };
        if input.write_all(frame.as_bytes()).is_err() { failed = true; break; }
        std::thread::sleep(Duration::from_millis(125).saturating_sub(before.elapsed()));
    }
    let Some(mut proc) = child else { return false };
    drop(proc.stdin.take());
    proc.wait().is_ok_and(|s| s.success()) && !failed
}
