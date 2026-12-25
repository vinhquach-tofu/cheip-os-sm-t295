//! Camera app: the preview runs while the app is open and the screen on,
//! the shutter takes a photo or starts and stops a video, the buttons flip
//! between front and rear and step through the rear lenses.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::camera::{self, CamInfo, Preview, Rec, Still};
use crate::controller::ui_handle;
use crate::{AppWindow, Cam, Shell};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

/// A photo is being taken: the preview stays off until the frame is in
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CAPTURING: AtomicBool = AtomicBool::new(false);
/// A frame is on its way to the interface: newer ones wait their turn
static PENDING: AtomicBool = AtomicBool::new(false);
/// The microphone works in recordings (off after one failed)
static REC_AUDIO: AtomicBool = AtomicBool::new(true);
/// Hardware Venus H.264 encoder works (auto-falls back to openh264enc if a pipeline fails)
static HW_ENC_OK: AtomicBool = AtomicBool::new(true);

#[derive(Default)]
struct St {
    cams: Vec<CamInfo>,
    idx: usize,
    /// The rear lens to go back to from the front camera
    rear: usize,
    preview: Option<Preview>,
    starting: bool,
    /// Screen rotation the preview was started for
    ui_rot: u32,
    retry_at: Option<Instant>,
    rec_path: Option<PathBuf>,
    rec_audio: bool,
    rec_hw: bool,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

fn image(w: u32, h: u32, data: &[u8]) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(data, w, h))
}

fn on_frame(generation: u64, w: u32, h: u32, data: Vec<u8>) {
    if generation != GENERATION.load(Ordering::Acquire) || PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&data, w, h);
    let _ = slint::invoke_from_event_loop(move || {
        PENDING.store(false, Ordering::Release);
        if generation != GENERATION.load(Ordering::Acquire) { return; }
        if let Some(ui) = ui_handle() {
            let c = ui.global::<Cam>();
            c.set_frame(Image::from_rgba8(pixels));
            c.set_live(true);
        }
    });
}

/// Clockwise degrees for photos and videos: the sensor's turn, adjusted for
/// screen rotation when the tablet/phone is held on its side
fn total_rot(cam: &CamInfo, ui_rot: u32) -> u32 {
    if cam.front {
        (cam.rotation + ui_rot % 360) % 360
    } else {
        (cam.rotation + 360 - ui_rot % 360) % 360
    }
}

fn push_labels(ui: &AppWindow, s: &St) {
    let c = ui.global::<Cam>();
    let Some(cam) = s.cams.get(s.idx) else { return };
    let mp = cam.mp();
    c.set_label(if mp > 0 { format!("{mp} MP · 4:3").into() } else { "4:3".into() });
    c.set_front(cam.front);
    let rears = s.cams.iter().filter(|c| !c.front).count();
    c.set_lens(if !cam.front && rears > 1 { cam.lens_label().into() } else { "".into() });
    // every lens on the side in use, as pills over the picture
    let side: Vec<usize> = (0..s.cams.len()).filter(|&i| s.cams[i].front == cam.front).collect();
    let labels: Vec<slint::SharedString> = side.iter().map(|&i| s.cams[i].lens_label().into()).collect();
    c.set_lens_cur(side.iter().position(|&i| i == s.idx).unwrap_or(0) as i32);
    c.set_lenses(slint::ModelRc::new(slint::VecModel::from(labels)));
    c.set_can_flip(s.cams.iter().any(|c| c.front) && rears > 0);
    c.set_has_flash(!cam.front && camera::torch_led().is_some());
}

fn stop_preview(s: &mut St) {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    s.starting = false;
    if let Some(p) = s.preview.take() {
        CAPTURING.store(true, Ordering::Release);
        std::thread::spawn(move || {
            p.finish();
            CAPTURING.store(false, Ordering::Release);
        });
    }
}

/// Leaving the app or switching camera: a recording ends and is kept
fn stop_all(ui: &AppWindow, s: &mut St) {
    if s.preview.as_ref().is_some_and(|p| p.recording) {
        stop_recording(ui, s);
    }
    stop_preview(s);
    camera::set_torch(false);
    ui.global::<Cam>().set_live(false);
    crate::ctl_audio::resume_for_camera();
}

// Start, switch and retry on a worker. CAPTURING stays set until the old
// source is fully released and the new pipeline is installed or discarded.
fn launch(ui: &AppWindow, s: &mut St, video: bool) {
    let Some(cam) = s.cams.get(s.idx).cloned() else { return };
    let c = ui.global::<Cam>();
    if !crate::perms::allowed("camera", "cam") {
        c.set_message(crate::i18n::tr("The camera is turned off for this app in Settings > Apps").into());
        s.retry_at = Some(Instant::now() + Duration::from_secs(3));
        return;
    }
    if CAPTURING.swap(true, Ordering::AcqRel) { return; }
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    s.starting = true;
    s.ui_rot = crate::ctl_rotate::current();
    let rot = total_rot(&cam, s.ui_rot);
    let res = c.get_vid_res();
    let qual = c.get_vid_qual();
    let mut hw = video && c.get_hw_enc() && HW_ENC_OK.load(Ordering::Relaxed);
    let mut audio = video && c.get_rec_mic() && REC_AUDIO.load(Ordering::Relaxed) && crate::perms::allowed("camera", "mic");
    // video recording with the microphone takes over the audio path: pause
    // music now and bring it back when recording stops (photos keep it on)
    if video && audio {
        crate::ctl_audio::pause_for_camera();
    }
    let old = s.preview.take();
    let failed_path = s.rec_path.take();
    c.set_recording(false);
    c.set_message("".into());
    std::thread::spawn(move || {
        drop(old);
        if let Some(path) = failed_path { let _ = std::fs::remove_file(path); }
        let path = video.then(|| camera::new_path("Videos", "VID", "mp4"));
        let result = loop {
            if GENERATION.load(Ordering::Acquire) != generation {
                CAPTURING.store(false, Ordering::Release);
                return;
            }
            let rec = path.as_deref().map(|path| Rec { path, rot, audio, res, qual, hw_enc: hw });
            match Preview::start(&cam, rot, cam.front, res, rec, move |w,h,data| on_frame(generation,w,h,data)) {
                Ok(p) => break Ok(p),
                Err(e) => {
                    eprintln!("camera: start failed: {e}");
                    if let Some(path) = &path { let _ = std::fs::remove_file(path); }
                    if hw { hw = false; HW_ENC_OK.store(false, Ordering::Relaxed); }
                    else if audio { audio = false; REC_AUDIO.store(false, Ordering::Relaxed); }
                    else { break Err(e); }
                }
            }
        };
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            let sh = ui.global::<Shell>();
            let c = ui.global::<Cam>();
            ST.with(|st| {
                let mut s = st.borrow_mut();
                s.starting = false;
                if GENERATION.load(Ordering::Acquire) != generation || !sh.get_app_open() || sh.get_app_id() != "camera" || sh.get_screen_off() {
                    std::thread::spawn(move || {
                        drop(result);
                        if let Some(path) = path { let _ = std::fs::remove_file(path); }
                        CAPTURING.store(false, Ordering::Release);
                    });
                    return;
                }
                match result {
                    Ok(p) => {
                        s.preview = Some(p);
                        s.retry_at = None;
                        s.rec_path = path;
                        s.rec_audio = audio;
                        s.rec_hw = hw;
                        c.set_recording(video);
                        if video {
                            c.set_rec_time("0:00".into());
                            if c.get_rec_mic() && !audio { crate::controller::toast(&ui, "Recording without audio"); }
                        }
                        if c.get_flash() == 2 && !cam.front { camera::set_torch(true); }
                    }
                    Err(_) => {
                        c.set_live(false);
                        if video { crate::controller::toast(&ui, "Video recording is not available"); }
                        else {
                            c.set_message(crate::i18n::tr("Camera not ready").into());
                            s.retry_at = Some(Instant::now() + Duration::from_secs(3));
                        }
                    }
                }
                CAPTURING.store(false, Ordering::Release);
            });
        });
    });
}

pub fn video_busy() -> bool {
    ST.with(|st| {
        let s = st.borrow();
        s.starting || s.preview.as_ref().is_some_and(|p| p.recording)
    }) || CAPTURING.load(Ordering::Acquire)
}

fn stop_recording(ui: &AppWindow, s: &mut St) {
    let Some(p) = s.preview.take() else { return };
    let c = ui.global::<Cam>();
    c.set_recording(false);
    GENERATION.fetch_add(1, Ordering::AcqRel);
    let thumb = c.get_frame();
    c.set_live(false);
    let path = s.rec_path.take();
    CAPTURING.store(true, Ordering::Release);
    std::thread::spawn(move || {
        let saved = p.finish() && path.as_ref().is_some_and(|p| p.metadata().is_ok_and(|m| m.len() > 0));
        CAPTURING.store(false, Ordering::Release);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_handle() {
                if saved {
                    let c = ui.global::<Cam>();
                    c.set_has_last(true);
                } else { crate::controller::toast(&ui, "Video could not be finalized"); }
            }
        });
    });
    c.set_last(thumb);
    crate::ctl_audio::resume_for_camera();
}

fn take_photo(ui: &AppWindow, s: &mut St) {
    let Some(cam) = s.cams.get(s.idx).cloned() else { return };
    let c = ui.global::<Cam>();
    if !crate::perms::allowed("camera", "cam") { return; }
    if c.get_busy() || s.preview.as_ref().is_some_and(|p| p.recording) || CAPTURING.load(Ordering::Acquire) {
        return;
    }
    c.set_busy(true);
    CAPTURING.store(true, Ordering::Release);
    GENERATION.fetch_add(1, Ordering::AcqRel);
    let old = s.preview.take();
    let rot = total_rot(&cam, crate::ctl_rotate::current());
    let wide = c.get_aspect() == 1;
    let flash = c.get_flash() == 1 && !cam.front;
    let torch = c.get_flash() == 2 && !cam.front;
    std::thread::spawn(move || {
        drop(old);
        if flash {
            camera::set_torch(true);
        }
        let got = Still::grab(&cam, 20);
        if flash {
            camera::set_torch(false);
        }
        // the camera is free: the preview comes back while the photo is saved
        CAPTURING.store(false, Ordering::Release);
        let res = got.and_then(|(w, h, data)| {
            let path = camera::new_path("Pictures", "IMG", "jpg");
            let (w, h, data) = if wide { camera::crop_16_9(w, h, data) } else { (w, h, data) };
            camera::save_jpeg(w, h, data, rot, &path).map(|thumb| (path, thumb))
        });
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            let c = ui.global::<Cam>();
            c.set_busy(false);
            match res {
                Ok((path, (tw, th, td))) => {
                    eprintln!("camera: saved {}", path.display());
                    c.set_last(image(tw, th, &td));
                    c.set_has_last(true);
                }
                Err(e) => {
                    eprintln!("camera: photo failed: {e}");
                    c.set_message(crate::i18n::tr("The photo could not be taken").into());
                }
            }
            if torch && ui.global::<Shell>().get_app_open() && ui.global::<Shell>().get_app_id() == "camera" && !ui.global::<Shell>().get_screen_off() && !c.get_front() && c.get_flash() == 2 {
                camera::set_torch(true);
            }
        });
    });
}

fn pref_i(key: &str) -> i32 {
    pref_i_def(key, 0)
}

fn pref_i_def(key: &str, def: i32) -> i32 {
    crate::controller::shared().and_then(|st| st.try_borrow().ok().and_then(|s| s.store.data.prefs.get(key).and_then(|v| v.parse().ok()))).unwrap_or(def)
}

/// Restart live preview (called when Camera resolution changes in Camera Settings)
pub fn restart_preview() {
    ST.with(|st| {
        let mut s = st.borrow_mut();
        if !s.preview.as_ref().is_some_and(|p| p.recording) { stop_preview(&mut s); }
    });
}

fn set_pref_i(key: &str, v: i32) {
    if let Some(st) = crate::controller::shared() {
        if let Ok(mut st) = st.try_borrow_mut() {
            st.store.data.prefs.insert(key.into(), v.to_string());
            st.store.save();
        }
    }
}

thread_local! {
    static COUNT: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// The self-timer stops (a second tap on the shutter, leaving the app)
fn stop_countdown(ui: &AppWindow) {
    COUNT.with(|c| c.borrow_mut().take());
    ui.global::<Cam>().set_counting(0);
}

/// The self-timer: the seconds over the picture, then the photo
fn start_countdown(ui: &AppWindow, secs: i32) {
    ui.global::<Cam>().set_counting(secs);
    let t = slint::Timer::default();
    t.start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let sh = ui.global::<Shell>();
        if sh.get_screen_off() || !(sh.get_app_open() && sh.get_app_id() == "camera") {
            stop_countdown(&ui);
            return;
        }
        let left = c.get_counting() - 1;
        if left > 0 {
            c.set_counting(left);
            ui.global::<Shell>().invoke_haptic();
            return;
        }
        stop_countdown(&ui);
        ST.with(|st| take_photo(&ui, &mut st.borrow_mut()));
    });
    COUNT.with(|c| *c.borrow_mut() = Some(t));
}

/// Every 250 ms on the interface thread
fn tick() {
    let Some(ui) = ui_handle() else { return };
    let sh = ui.global::<Shell>();
    let c = ui.global::<Cam>();
    let want = c.get_available() && sh.get_app_open() && sh.get_app_id() == "camera" && !sh.get_screen_off();
    ST.with(|st| {
        let mut s = st.borrow_mut();
        if !want {
            if c.get_counting() > 0 { stop_countdown(&ui); }
            if s.starting || s.preview.is_some() || c.get_live() {
                stop_all(&ui, &mut s);
            }
            if c.get_review() && !sh.get_app_open() {
                c.set_review(false);
            }
            return;
        }
        if s.preview.is_some() && !crate::perms::allowed("camera", "cam") {
            stop_all(&ui, &mut s);
            return;
        }
        if c.get_level() {
            match crate::ctl_rotate::roll_deg() {
                Some(r) => {
                    // a little smoothing: the sensor is read four times a second
                    c.set_roll(if c.get_roll_ok() { c.get_roll() * 0.4 + r * 0.6 } else { r });
                    c.set_roll_ok(true);
                }
                None => c.set_roll_ok(false),
            }
        }
        let running = s.preview.as_ref().map(|p| (p.error(), p.recording, p.elapsed()));
        if let Some((err, recording, elapsed)) = running {
            if let Some(e) = err {
                eprintln!("camera: {e}");
                let early_hw = recording && s.rec_hw && elapsed < Duration::from_secs(3);
                let early_audio = recording && s.rec_audio && elapsed < Duration::from_secs(3);
                if early_hw {
                    // Hardware Venus pipeline rejected caps/buffer: retry smoothly with openh264enc
                    HW_ENC_OK.store(false, Ordering::Relaxed);
                    launch(&ui, &mut s, true);
                } else if early_audio {
                    REC_AUDIO.store(false, Ordering::Relaxed);
                    launch(&ui, &mut s, true);
                } else {
                    if recording {
                        stop_recording(&ui, &mut s);
                    }
                    stop_preview(&mut s);
                    c.set_message(crate::i18n::tr("Camera stopped").into());
                    s.retry_at = Some(Instant::now() + Duration::from_secs(3));
                }
                return;
            }
            if recording {
                let t = elapsed.as_secs();
                c.set_rec_time(format!("{}:{:02}", t / 60, t % 60).into());
            } else if crate::ctl_rotate::current() != s.ui_rot {
                // the phone turned: the picture turns with it
                stop_preview(&mut s);
            }
            return;
        }
        if CAPTURING.load(Ordering::Acquire) || s.retry_at.is_some_and(|t| Instant::now() < t) {
            return;
        }
        launch(&ui, &mut s, false);
    });
}

fn switch_to(ui: &AppWindow, idx: usize) {
    ST.with(|st| {
        let mut s = st.borrow_mut();
        if CAPTURING.load(Ordering::Acquire) || idx == s.idx || idx >= s.cams.len() || s.preview.as_ref().is_some_and(|p| p.recording) {
            return;
        }
        stop_preview(&mut s);
        camera::set_torch(false);
        s.idx = idx;
        if !s.cams[idx].front {
            s.rear = idx;
        }
        s.retry_at = None;
        ui.global::<Cam>().set_live(false);
        push_labels(ui, &s);
    });
}

/// `live`: on the phone (not the demo)
pub fn wire(ui: &AppWindow, live: bool) {
    let cams = if live { camera::list() } else { Vec::new() };
    for c in &cams {
        eprintln!("camera: {} {} {} rot {} max {:?}", c.id, c.model, if c.front { "front" } else { "rear" }, c.rotation, c.max);
    }
    let c = ui.global::<Cam>();
    c.set_available(!cams.is_empty());
    ST.with(|st| {
        let mut s = st.borrow_mut();
        s.cams = cams;
        push_labels(ui, &s);
    });
    if let Some(p) = camera::latest() {
        // the thumbnail of the newest photo, small, off the interface thread
        std::thread::spawn(move || {
            let Ok(img) = image::open(&p) else { return };
            let t = img.thumbnail(160, 160).to_rgba8();
            let (w, h) = (t.width(), t.height());
            let data = t.into_raw();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_handle() {
                    let c = ui.global::<Cam>();
                    c.set_last(image(w, h, &data));
                    c.set_has_last(true);
                }
            });
        });
    }

    c.on_shutter(|| {
        let Some(ui) = ui_handle() else { return };
        ST.with(|st| {
            let mut s = st.borrow_mut();
            if ui.global::<Cam>().get_mode() == 1 {
                if s.preview.as_ref().is_some_and(|p| p.recording) {
                    stop_recording(&ui, &mut s);
                } else if !CAPTURING.load(Ordering::Acquire) {
                    if crate::ctl_rec::busy() {
                        crate::controller::toast(&ui, "Stop screen recording before recording video");
                    } else {
                        launch(&ui, &mut s, true);
                    }
                }
            } else {
                let c = ui.global::<Cam>();
                if c.get_counting() > 0 {
                    stop_countdown(&ui);
                } else if c.get_timer() > 0 && !c.get_busy() {
                    start_countdown(&ui, c.get_timer());
                } else {
                    take_photo(&ui, &mut s);
                }
            }
        });
    });
    c.set_timer(match pref_i("cam_timer") { 3 => 3, 10 => 10, _ => 0 });
    c.set_aspect(pref_i("cam_aspect").clamp(0, 1));
    c.set_vid_res(pref_i_def("cam_res", 1).clamp(0, 2));
    c.set_vid_qual(pref_i_def("cam_vqual", 1).clamp(0, 2));
    let limited = crate::update::is_gtolte_device();
    c.set_compact_video(limited);
    c.set_hw_enc(pref_i_def("cam_hwenc", if limited { 0 } else { 1 }) != 0);
    c.set_rec_mic(pref_i_def("cam_mic", 1) != 0);
    c.set_grid(pref_i("cam_grid") == 1);
    c.set_level(pref_i("cam_level") == 1);
    c.on_vid_res_next(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        if video_busy() { return; }
        let next = (c.get_vid_res() + 1) % 3;
        c.set_vid_res(next);
        set_pref_i("cam_res", next);
        restart_preview();
    });
    c.on_timer_next(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let t = match c.get_timer() { 0 => 3, 3 => 10, _ => 0 };
        c.set_timer(t);
        set_pref_i("cam_timer", t);
    });
    c.on_aspect_next(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let a = 1 - c.get_aspect().clamp(0, 1);
        c.set_aspect(a);
        set_pref_i("cam_aspect", a);
    });
    c.on_grid_toggle(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let g = !c.get_grid();
        c.set_grid(g);
        set_pref_i("cam_grid", g as i32);
    });
    c.on_pick_lens(|i| {
        let Some(ui) = ui_handle() else { return };
        let next = ST.with(|st| {
            let s = st.borrow();
            let front = s.cams.get(s.idx)?.front;
            (0..s.cams.len()).filter(|&k| s.cams[k].front == front).nth(i.max(0) as usize)
        });
        if let Some(k) = next {
            switch_to(&ui, k);
        }
    });
    c.on_flip(|| {
        let Some(ui) = ui_handle() else { return };
        let next = ST.with(|st| {
            let s = st.borrow();
            let cur = s.cams.get(s.idx)?;
            if cur.front {
                Some(s.rear)
            } else {
                s.cams.iter().position(|c| c.front)
            }
        });
        if let Some(i) = next {
            switch_to(&ui, i);
        }
    });
    c.on_next_lens(|| {
        let Some(ui) = ui_handle() else { return };
        let next = ST.with(|st| {
            let s = st.borrow();
            let rears: Vec<usize> = (0..s.cams.len()).filter(|&i| !s.cams[i].front).collect();
            let at = rears.iter().position(|&i| i == s.idx)?;
            Some(rears[(at + 1) % rears.len()])
        });
        if let Some(i) = next {
            switch_to(&ui, i);
        }
    });
    c.on_flash_mode(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let m = (c.get_flash() + 1) % 3;
        c.set_flash(m);
        let running = ST.with(|st| st.borrow().preview.is_some());
        camera::set_torch(m == 2 && running && !c.get_front());
    });
    c.on_set_mode(|m| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        if !c.get_recording() && !c.get_busy() && !video_busy() && c.get_counting() == 0 {
            c.set_mode(m);
        }
    });
    c.on_open_last(|| {
        let Some(p) = camera::latest() else { return };
        let title = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        std::thread::spawn(move || {
            let is_video = p.extension().is_some_and(|e| e == "mp4");
            let img = if is_video {
                let dst = crate::media::thumb_path(&p);
                crate::media::video_thumb(&p, &dst, 720).and_then(|_| image::open(&dst).ok())
            } else {
                image::open(&p).ok()
            };
            let pic = img.map(|i| i.thumbnail(1080, 1920).to_rgba8()).map(|t| (t.width(), t.height(), t.into_raw()));
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = ui_handle() else { return };
                let c = ui.global::<Cam>();
                if let Some((w, h, d)) = pic {
                    c.set_review_image(image(w, h, &d));
                }
                c.set_review_title(if is_video { format!("{title} · in Videos").into() } else { format!("{title} · in Pictures").into() });
                c.set_review(true);
            });
        });
    });
    c.on_close_review(|| {
        if let Some(ui) = ui_handle() {
            ui.global::<Cam>().set_review(false);
        }
    });

    if live {
        let t = slint::Timer::default();
        t.start(slint::TimerMode::Repeated, Duration::from_millis(250), tick);
        TIMER.with(|x| *x.borrow_mut() = Some(t));
    }
}
