//! Camera: libcamera through GStreamer (libcamerasrc). The phone's sensors
//! come from the device tree (each one says where it faces and how it is
//! turned on the board), the picture is turned upright here before it goes
//! to the interface, to the photo or to the video file.
//!
//! Preview: bounded frames, turned, to an appsink in RGBA.
//! Photo: the preview stops, the camera runs once more at the sensor's full
//! size for a few frames (the exposure settles), the last one is saved as
//! JPEG in ~/Pictures.
//! Video: the same preview with a second branch to H.264 + AAC in MP4, in
//! ~/Videos.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct CamInfo {
    /// libcamera's camera id: the sensor's device tree path
    pub id: String,
    pub front: bool,
    /// Degrees clockwise the picture needs to stand upright on the phone
    pub rotation: u32,
    /// "imx363", "s5k3m3"... from the compatible
    pub model: String,
    /// Largest frame the sensor gives (0 when unknown)
    pub max: (u32, u32),
}

impl CamInfo {
    /// Rear lenses by what they are, as a zoom label
    pub fn lens_label(&self) -> &'static str {
        match self.model.as_str() {
            "s5k3m3" => "0.5×",
            _ => "1×",
        }
    }
    /// Megapixels of a photo
    pub fn mp(&self) -> u32 {
        ((self.max.0 as u64 * self.max.1 as u64 + 500_000) / 1_000_000) as u32
    }
}

/// Sensors from the V4L2 subdevices that carry a device tree "orientation"
/// (the camera sensors; the camss blocks have none). Rear first, the main
/// lens before the others.
pub fn list() -> Vec<CamInfo> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/sys/class/video4linux") else { return out };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("v4l-subdev") {
            continue;
        }
        let Ok(node) = std::fs::canonicalize(e.path().join("device/of_node")) else { continue };
        let Some(orient) = read_u32(&node.join("orientation")) else { continue };
        let node_s = node.to_string_lossy().to_string();
        let Some(i) = node_s.find("/devicetree/base/") else { continue };
        let id = format!("/base/{}", &node_s[i + "/devicetree/base/".len()..]);
        let model = std::fs::read(node.join("compatible"))
            .ok()
            .and_then(|c| c.split(|b| *b == 0).next().map(|s| String::from_utf8_lossy(s).to_string()))
            .map(|c| c.rsplit(',').next().unwrap_or("").to_string())
            .unwrap_or_default();
        let max = max_size(&Path::new("/dev").join(&name)).unwrap_or((0, 0));
        let front = orient == 0;
        let mut rotation = read_u32(&node.join("rotation")).unwrap_or(0) % 360;
        // Upstream SM-T290/T295 DT specifies GC2375H front sensor rotation=90 (CCW),
        // while camera.rs rotates clockwise (vendor MountAngle=270 CW).
        if front && model == "gc2375h" && rotation == 90 {
            rotation = 270;
        }
        out.push(CamInfo { id, front, rotation, model, max });
    }
    let rank = |c: &CamInfo| (c.front, c.lens_label() != "1×", c.id.clone());
    out.sort_by_key(rank);
    out
}

/// A big-endian u32 device tree property
fn read_u32(p: &Path) -> Option<u32> {
    let b = std::fs::read(p).ok()?;
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

/// The largest frame size the sensor lists on its pad 0
#[cfg(feature = "native")]
fn max_size(dev: &Path) -> Option<(u32, u32)> {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    #[derive(Default)]
    struct CodeEnum {
        index: u32,
        pad: u32,
        code: u32,
        which: u32,
        flags: u32,
        stream: u32,
        reserved: [u32; 6],
    }
    #[repr(C)]
    #[derive(Default)]
    struct SizeEnum {
        index: u32,
        pad: u32,
        code: u32,
        min_width: u32,
        max_width: u32,
        min_height: u32,
        max_height: u32,
        which: u32,
        stream: u32,
        reserved: [u32; 7],
    }
    // _IOWR('V', 2, struct v4l2_subdev_mbus_code_enum), _IOWR('V', 74, struct v4l2_subdev_frame_size_enum)
    const ENUM_CODE: u32 = (3 << 30) | ((std::mem::size_of::<CodeEnum>() as u32) << 16) | (0x56 << 8) | 2;
    const ENUM_SIZE: u32 = (3 << 30) | ((std::mem::size_of::<SizeEnum>() as u32) << 16) | (0x56 << 8) | 74;
    const WHICH_ACTIVE: u32 = 1;
    let f = std::fs::File::open(dev).ok()?;
    let mut best = (0u32, 0u32);
    for ci in 0..16 {
        let mut c = CodeEnum { index: ci, which: WHICH_ACTIVE, ..Default::default() };
        // SAFETY: the struct matches the kernel's layout for this ioctl
        if unsafe { libc::ioctl(f.as_raw_fd(), ENUM_CODE as _, &mut c) } != 0 {
            break;
        }
        for si in 0..16 {
            let mut s = SizeEnum { index: si, code: c.code, which: WHICH_ACTIVE, ..Default::default() };
            // SAFETY: as above
            if unsafe { libc::ioctl(f.as_raw_fd(), ENUM_SIZE as _, &mut s) } != 0 {
                break;
            }
            if s.max_width as u64 * s.max_height as u64 > best.0 as u64 * best.1 as u64 {
                best = (s.max_width, s.max_height);
            }
        }
    }
    (best.0 > 0).then_some(best)
}

#[cfg(not(feature = "native"))]
fn max_size(_dev: &Path) -> Option<(u32, u32)> {
    None
}

/// videoflip method for `deg` clockwise, then a left-right mirror
pub fn flip_method(deg: u32, mirror: bool) -> &'static str {
    match (deg % 360, mirror) {
        (0, false) => "none",
        (90, false) => "clockwise",
        (180, false) => "rotate-180",
        (270, false) => "counterclockwise",
        (0, true) => "horizontal-flip",
        (90, true) => "upper-left-diagonal",
        (180, true) => "vertical-flip",
        _ => "upper-right-diagonal",
    }
}

static SD_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Where the camera saves when the user chose the microSD card (Settings >
/// microSD card): Some(mount) for the card, None for internal storage
pub fn set_sd_dir(dir: Option<PathBuf>) {
    if let Ok(mut d) = SD_DIR.lock() {
        *d = dir;
    }
}

fn save_base() -> PathBuf {
    match SD_DIR.lock().ok().and_then(|d| d.clone()) {
        Some(m) => m.join("Cheip"),
        None => crate::files::home(),
    }
}

/// ~/Pictures/IMG_20261207_153012.jpg (a _2, _3... when taken in the same second)
pub fn new_path(dir: &str, prefix: &str, ext: &str) -> PathBuf {
    let d = save_base().join(dir);
    let _ = std::fs::create_dir_all(&d);
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
    let mut p = d.join(format!("{prefix}_{stamp}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = d.join(format!("{prefix}_{stamp}_{n}.{ext}"));
        n += 1;
    }
    p
}

/// The newest photo or video the camera saved, for the thumbnail
pub fn latest() -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let mut bases = vec![crate::files::home()];
    if let Some(m) = SD_DIR.lock().ok().and_then(|d| d.clone()) {
        bases.insert(0, m.join("Cheip"));
    }
    for base in bases {
        for (dir, pre) in [("Pictures", "IMG_"), ("Videos", "VID_")] {
            let Ok(rd) = std::fs::read_dir(base.join(dir)) else { continue };
            for e in rd.flatten() {
                if !e.file_name().to_string_lossy().starts_with(pre) {
                    continue;
                }
                let Ok(t) = e.metadata().and_then(|m| m.modified()) else { continue };
                if best.as_ref().is_none_or(|(bt, _)| t > *bt) {
                    best = Some((t, e.path()));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

/// The torch/flash LED (white:flash on the G8X), with its top brightness
pub fn torch_led() -> Option<(PathBuf, u32)> {
    let rd = std::fs::read_dir("/sys/class/leds").ok()?;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_lowercase();
        if n.contains("flash") || n.contains("torch") {
            let max = std::fs::read_to_string(e.path().join("max_brightness")).ok()?.trim().parse().ok()?;
            return Some((e.path(), max));
        }
    }
    None
}

pub fn set_torch(on: bool) {
    if let Some((p, max)) = torch_led() {
        let _ = std::fs::write(p.join("brightness"), if on { max.to_string() } else { "0".into() });
    }
}

/// The middle of a frame at 16:9 (the sensor gives 4:3): the long side
/// stays, the short one is cut
pub fn crop_16_9(w: u32, h: u32, rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    let Some(img) = image::RgbaImage::from_raw(w, h, rgba.clone()) else { return (w, h, rgba) };
    let (nw, nh) = if w >= h { (w, (w * 9 / 16).min(h)) } else { ((h * 9 / 16).min(w), h) };
    if nw == w && nh == h {
        return (w, h, rgba);
    }
    let cut = image::imageops::crop_imm(&img, (w - nw) / 2, (h - nh) / 2, nw, nh).to_image();
    (nw, nh, cut.into_raw())
}

/// Turn a captured RGBA frame upright and save it as JPEG; gives back a
/// small RGBA thumbnail of it
pub fn save_jpeg(w: u32, h: u32, rgba: Vec<u8>, rot: u32, dst: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let img = image::RgbaImage::from_raw(w, h, rgba).ok_or("bad frame")?;
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let rgb = match rot % 360 {
        90 => image::imageops::rotate90(&rgb),
        180 => image::imageops::rotate180(&rgb),
        270 => image::imageops::rotate270(&rgb),
        _ => rgb,
    };
    let tmp = dst.with_extension("part");
    let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut wr = std::io::BufWriter::new(f);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut wr, 92).encode_image(&rgb).map_err(|e| e.to_string())?;
    drop(wr);
    std::fs::rename(&tmp, dst).map_err(|e| e.to_string())?;
    let t = image::DynamicImage::ImageRgb8(rgb).thumbnail(160, 160).to_rgba8();
    Ok((t.width(), t.height(), t.into_raw()))
}

#[cfg(feature = "native")]
pub use real::{Preview, Rec, Still};

#[cfg(feature = "native")]
mod real {
    use super::{flip_method, CamInfo};
    use crate::media;
    use gstreamer as gst;
    use gstreamer::prelude::*;
    use gstreamer_app as gst_app;
    use std::os::fd::AsRawFd;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const V4L2_CID_FOCUS_ABSOLUTE: u32 = 0x009a_090a;
    static LAST_FOCUS: AtomicI32 = AtomicI32::new(350);

    #[repr(C)]
    struct V4l2Control {
        id: u32,
        value: i32,
    }

    fn find_lens_dev() -> Option<&'static PathBuf> {
        static LENS: OnceLock<Option<PathBuf>> = OnceLock::new();
        LENS.get_or_init(|| {
            let rd = std::fs::read_dir("/sys/class/video4linux").ok()?;
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if !name.starts_with("v4l-subdev") {
                    continue;
                }
                let dev_name = std::fs::read_to_string(e.path().join("name")).unwrap_or_default().to_lowercase();
                if ["dw9714", "gt9772", "ak7375", "lc898", "ad5820", "bu64754", "vcm"].iter().any(|k| dev_name.contains(k)) {
                    return Some(PathBuf::from("/dev").join(name));
                }
            }
            None
        })
        .as_ref()
    }

    /// Keeps the VCM lens subdevice open for the lifetime of a preview or still
    /// capture so kernel runtime PM (e.g. dw9714 + pm8953_l17) stays powered
    /// and holds the focused lens position instead of resetting to 0 on close.
    struct LensHandle(std::fs::File);

    impl LensHandle {
        fn open() -> Option<Self> {
            let dev = find_lens_dev()?;
            std::fs::OpenOptions::new().read(true).write(true).open(dev).ok().map(Self)
        }

        fn set_focus(&self, pos: i32) -> bool {
            let pos = pos.clamp(0, 1023);
            const VIDIOC_S_CTRL: u32 = (3 << 30) | ((std::mem::size_of::<V4l2Control>() as u32) << 16) | (0x56 << 8) | 28;
            let mut ctrl = V4l2Control { id: V4L2_CID_FOCUS_ABSOLUTE, value: pos };
            // SAFETY: matches kernel struct v4l2_control layout for VIDIOC_S_CTRL
            unsafe { libc::ioctl(self.0.as_raw_fd(), VIDIOC_S_CTRL as _, &mut ctrl) == 0 }
        }
    }

    /// Fast center-ROI edge-contrast sharpness metric for coarse-to-fine VCM autofocus
    fn focus_sharpness(w: u32, h: u32, rgba: &[u8]) -> f32 {
        let (w, h) = (w as usize, h as usize);
        if w < 16 || h < 16 || rgba.len() < w * h * 4 {
            return 0.0;
        }
        let (x0, x1) = (w / 3, (w * 2) / 3);
        let (y0, y1) = (h / 3, (h * 2) / 3);
        let mut acc: u64 = 0;
        let mut cnt: u64 = 0;
        let mut y = y0;
        while y + 4 < y1 {
            let row = y * w * 4;
            let row_next = (y + 4) * w * 4;
            let mut x = x0;
            while x + 4 < x1 {
                let p = row + x * 4;
                let g = rgba[p + 1] as i32;
                let gx = rgba[p + 17] as i32;
                let gy = rgba[row_next + x * 4 + 1] as i32;
                acc += (g - gx).unsigned_abs() as u64 + (g - gy).unsigned_abs() as u64;
                cnt += 1;
                x += 4;
            }
            y += 4;
        }
        if cnt == 0 { 0.0 } else { acc as f32 / cnt as f32 }
    }

    struct AfSweep {
        lens: Arc<LensHandle>,
        steps: Vec<i32>,
        idx: usize,
        settle: u8,
        best_pos: i32,
        best_score: f32,
        fine: bool,
        done: bool,
    }

    impl AfSweep {
        fn new(lens: Arc<LensHandle>) -> Self {
            let steps = vec![120, 220, 320, 420, 520, 620, 720, 820];
            // Position once, before the first settling interval. Restarting
            // this interval whenever idx == 0 prevented the first score.
            lens.set_focus(steps[0]);
            Self {
                lens,
                steps,
                idx: 0,
                settle: 4,
                best_pos: 350,
                best_score: -1.0,
                fine: false,
                done: false,
            }
        }
        fn on_frame(&mut self, w: u32, h: u32, rgba: &[u8]) {
            if self.done {
                return;
            }
            if self.settle > 0 {
                self.settle -= 1;
                return;
            }
            let score = focus_sharpness(w, h, rgba);
            let cur_pos = self.steps[self.idx];
            if score > self.best_score {
                self.best_score = score;
                self.best_pos = cur_pos;
            }
            self.idx += 1;
            if self.idx < self.steps.len() {
                self.lens.set_focus(self.steps[self.idx]);
                self.settle = 2;
            } else if !self.fine {
                self.fine = true;
                let b = self.best_pos;
                self.steps = vec![(b - 45).max(40), b, (b + 45).min(980)];
                self.idx = 0;
                self.lens.set_focus(self.steps[0]);
                self.settle = 2;
            } else {
                // Never reuse a transient scan position for a still or movie.
                if self.best_score <= 0.0 { self.best_pos = LAST_FOCUS.load(Ordering::Relaxed); }
                if self.lens.set_focus(self.best_pos) {
                    LAST_FOCUS.store(self.best_pos, Ordering::Relaxed);
                    eprintln!("camera: af locked pos {} (score {:.2})", self.best_pos, self.best_score);
                }
                self.done = true;
            }
        }
    }

    #[test]
    fn autofocus_finishes_both_passes_on_a_flat_scene() {
        let lens = Arc::new(LensHandle(std::fs::File::open("/dev/null").unwrap()));
        let mut sweep = AfSweep::new(lens);
        for _ in 0..45 { sweep.on_frame(24, 24, &[96; 24 * 24 * 4]); }
        assert!(sweep.fine && sweep.done);
        assert_eq!(sweep.best_pos, LAST_FOCUS.load(Ordering::Relaxed));
    }

    fn make(name: &str) -> Result<gst::Element, String> {
        gst::ElementFactory::make(name).build().map_err(|_| format!("GStreamer element {name} missing"))
    }

    fn source(cam: &CamInfo) -> Result<gst::Element, String> {
        let src = make("libcamerasrc")?;
        src.set_property("camera-name", &cam.id);
        Ok(src)
    }

    fn rgba_caps(w: u32, h: u32) -> gst::Caps {
        gst::Caps::builder("video/x-raw").field("format", "RGBA").field("width", w as i32).field("height", h as i32).build()
    }

    fn preview_caps(res: i32) -> gst::Caps {
        // Choose SoftISP resolution tier: 0=480p Smooth, 1=720p Balanced, 2=960p Sharp
        let spec = match res {
            0 => "video/x-raw,format=RGBA,width=640,height=480;\
                  video/x-raw,format=RGBA,width=800,height=600;\
                  video/x-raw,format=RGBA,width=960,height=720;\
                  video/x-raw,format=RGBA,width=[320,1280],height=[240,960];\
                  video/x-raw,format=RGBA",
            2 => "video/x-raw,format=RGBA,width=1280,height=960;\
                  video/x-raw,format=RGBA,width=1024,height=768;\
                  video/x-raw,format=RGBA,width=960,height=720;\
                  video/x-raw,format=RGBA,width=[320,1640],height=[240,1240];\
                  video/x-raw,format=RGBA",
            _ => "video/x-raw,format=RGBA,width=960,height=720;\
                  video/x-raw,format=RGBA,width=800,height=600;\
                  video/x-raw,format=RGBA,width=640,height=480;\
                  video/x-raw,format=RGBA,width=1024,height=768;\
                  video/x-raw,format=RGBA,width=[320,1640],height=[240,1240];\
                  video/x-raw,format=RGBA",
        };
        spec.parse()
            .unwrap_or_else(|_| gst::Caps::builder("video/x-raw").field("format", "RGBA").build())
    }

    fn appsink<F>(on_frame: F) -> gst_app::AppSink
    where
        F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
    {
        let sink = gst_app::AppSink::builder()
            .caps(&gst::Caps::builder("video/x-raw").field("format", "RGBA").build())
            .max_buffers(1)
            .drop(true)
            .sync(false)
            .build();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some((w, h, data)) = media::sample_rgba(&sample) {
                        on_frame(w, h, data);
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        sink
    }

    /// The running camera: preview only, or preview and recording
    pub struct Preview {
        pipe: gst::Pipeline,
        _lens: Option<Arc<LensHandle>>,
        pub recording: bool,
        started: Instant,
    }

    pub struct Rec<'a> {
        pub path: &'a Path,
        /// Degrees clockwise for the file
        pub rot: u32,
        pub audio: bool,
        /// 0 = 480p Smooth, 1 = 720p Balanced, 2 = 960p Sharp
        pub res: i32,
        /// 0 = Low 1.5 Mbps, 1 = Medium 3 Mbps, 2 = High 5 Mbps
        pub qual: i32,
        /// Prefer Qualcomm Venus hardware H.264 encoder (v4l2h264enc) when available
        pub hw_enc: bool,
    }

    impl Preview {
        /// `rot` clockwise and `mirror` for the screen; with `rec`, the file
        /// gets its own turned (never mirrored) copy of the frames
        pub fn start<F>(cam: &CamInfo, rot: u32, mirror: bool, res: i32, rec: Option<Rec>, on_frame: F) -> Result<Self, String>
        where
            F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
        {
            if !media::gst_ready() {
                return Err("GStreamer not available".into());
            }
            let pipe = gst::Pipeline::new();
            let src = source(cam)?;
            let pconv = make("videoconvert")?;
            let caps = make("capsfilter")?;
            let eff_res = rec.as_ref().map(|r| r.res).unwrap_or(res);
            let gto = crate::update::is_gtolte_device();
            // The SoftISP supplies sensor-native sizes such as 1600x1200.
            // videoconvert alone cannot resize; cap BEFORE the flip and tee.
            let input = if gto {
                let rate = make("videorate")?;
                rate.set_property("drop-only", true);
                rate.set_property("max-rate", if rec.is_some() { 15i32 } else { 20i32 });
                let scale = make("videoscale")?;
                scale.set_property_from_str("method", "bilinear");
                let (w,h) = match eff_res { 0 => (480,360), 2 => (800,600), _ => (640,480) };
                caps.set_property("caps", gst::Caps::builder("video/x-raw").field("format", "RGBA")
                    .field("width", w).field("height", h).field("pixel-aspect-ratio", gst::Fraction::new(1, 1)).build());
                pipe.add_many([&src, &rate, &scale]).map_err(|e| e.to_string())?;
                gst::Element::link_many([&src, &rate, &scale]).map_err(|e| e.to_string())?;
                scale
            } else {
                caps.set_property("caps", preview_caps(eff_res));
                pipe.add(&src).map_err(|e| e.to_string())?;
                src
            };
            let flip = make("videoflip")?;
            flip.set_property_from_str("method", flip_method(rot, mirror));
            let lens = if !cam.front {
                LensHandle::open().map(|l| {
                    l.set_focus(LAST_FOCUS.load(Ordering::Relaxed));
                    Arc::new(l)
                })
            } else {
                None
            };
            let af = lens.as_ref().filter(|_| rec.is_none()).map(|l| Mutex::new(AfSweep::new(Arc::clone(l))));
            let sink = appsink(move |w, h, data| {
                if let Some(af) = &af {
                    if let Ok(mut g) = af.try_lock() {
                        g.on_frame(w, h, &data);
                    }
                }
                on_frame(w, h, data);
            });
            pipe.add_many([&pconv, &caps, &flip, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            let recording = rec.is_some();
            if let Some(r) = rec {
                let tee = make("tee")?;
                let q1 = make("queue")?;
                q1.set_property_from_str("leaky", "downstream");
                q1.set_property("max-size-buffers", 1u32);
                let q2 = make("queue")?;
                // Bounded leaky encode queue keeps live preview smooth even on CPU spikes
                q2.set_property_from_str("leaky", "downstream");
                q2.set_property("max-size-buffers", 2u32);
                q2.set_property("max-size-time", 0u64);
                q2.set_property("max-size-bytes", 0u32);
                let conv = make("videoconvert")?;
                let fmt_caps = make("capsfilter")?;
                let tier = r.qual.clamp(0, 2) as usize;
                let bitrate: u32 = if gto { [800_000, 1_200_000, 1_800_000][tier] }
                    else { [1_500_000, 3_000_000, 5_000_000][tier] };
                // Creation alone does not prove the driver can allocate buffers.
                let hw_try = if r.hw_enc { make("v4l2h264enc").ok() } else { None };
                let enc = if let Some(hw) = hw_try {
                    if gto && hw.find_property("extra-controls").is_some() {
                        hw.set_property("extra-controls", gst::Structure::builder("controls")
                            .field("video_bitrate", bitrate as i32).field("video_peak_bitrate", 2_000_000i32).build());
                    }
                    fmt_caps.set_property("caps", gst::Caps::builder("video/x-raw").field("format", "NV12").build());
                    eprintln!("camera: video encoder = v4l2h264enc (hardware Venus, {} kbps)", bitrate / 1000);
                    hw
                } else {
                    fmt_caps.set_property("caps", gst::Caps::builder("video/x-raw").field("format", "I420").build());
                    let sw = make("openh264enc")?;
                    if gto {
                        sw.set_property_from_str("rate-control", "bitrate");
                        sw.set_property("max-bitrate", (bitrate + 400_000).min(2_000_000));
                    }
                    sw.set_property("bitrate", bitrate);
                    sw.set_property_from_str("complexity", "low");
                    if sw.find_property("multi-thread").is_some() {
                        sw.set_property("multi-thread", 2u32);
                    }
                    if sw.find_property("gop-size").is_some() {
                        sw.set_property("gop-size", 30u32);
                    }
                    eprintln!("camera: video encoder = openh264enc (2 threads, {} kbps)", bitrate / 1000);
                    sw
                };
                let parse = make("h264parse")?;
                let mux = make("mp4mux")?;
                let file = make("filesink")?;
                file.set_property("location", r.path.to_string_lossy().to_string());
                let share_flip = !mirror && r.rot == rot;
                if share_flip {
                    // Rear camera: flip ONCE before tee instead of running two CPU videoflips!
                    pipe.add_many([&tee, &q1, &q2, &conv, &fmt_caps, &enc, &parse, &mux, &file]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&input, &pconv, &caps, &flip, &tee]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&tee, &q1, sink.upcast_ref()]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&tee, &q2, &conv, &fmt_caps, &enc, &parse, &mux]).map_err(|e| e.to_string())?;
                } else {
                    let vflip = make("videoflip")?;
                    vflip.set_property_from_str("method", flip_method(r.rot, false));
                    pipe.add_many([&tee, &q1, &q2, &vflip, &conv, &fmt_caps, &enc, &parse, &mux, &file]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&input, &pconv, &caps, &tee]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&tee, &q1, &flip, sink.upcast_ref()]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&tee, &q2, &vflip, &conv, &fmt_caps, &enc, &parse, &mux]).map_err(|e| e.to_string())?;
                }
                mux.link(&file).map_err(|e| e.to_string())?;
                if r.audio {
                    let asrc = make("alsasrc")?;
                    let aconv = make("audioconvert")?;
                    let ares = make("audioresample")?;
                    let acaps = make("capsfilter")?;
                    acaps.set_property("caps", gst::Caps::builder("audio/x-raw").field("rate", 48000i32).field("channels", 1i32).build());
                    let aq = make("queue")?;
                    let aenc = make("fdkaacenc").or_else(|_| make("avenc_aac"))?;
                    pipe.add_many([&asrc, &aconv, &ares, &acaps, &aq, &aenc]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&asrc, &aconv, &ares, &acaps, &aq, &aenc, &mux]).map_err(|e| e.to_string())?;
                }
            } else {
                gst::Element::link_many([&input, &pconv, &caps, &flip, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            }
            if let Err(e) = pipe.set_state(gst::State::Playing) {
                let _ = pipe.set_state(gst::State::Null);
                return Err(format!("camera did not start: {e}"));
            }
            Ok(Preview { pipe, _lens: lens, recording, started: Instant::now() })
        }

        pub fn elapsed(&self) -> Duration {
            self.started.elapsed()
        }

        /// The first error on the bus, if any
        pub fn error(&self) -> Option<String> {
            let bus = self.pipe.bus()?;
            while let Some(msg) = bus.pop() {
                if let gst::MessageView::Error(e) = msg.view() {
                    return Some(format!("{} ({})", e.error(), e.debug().map(|d| d.to_string()).unwrap_or_default()));
                }
            }
            None
        }

        /// End the file cleanly (the muxer writes its index on EOS), then stop
        pub fn finish(self) -> bool {
            !self.recording || (self.pipe.send_event(gst::event::Eos::new()) && self.pipe.bus()
                .and_then(|bus| bus.timed_pop_filtered(gst::ClockTime::from_seconds(5), &[gst::MessageType::Eos, gst::MessageType::Error]))
                .is_some_and(|msg| matches!(msg.view(), gst::MessageView::Eos(_))))
        }
    }

    impl Drop for Preview {
        fn drop(&mut self) {
            let _ = self.pipe.set_state(gst::State::Null);
        }
    }

    /// One full-size frame, after `settle` frames for the exposure
    pub struct Still;

    impl Still {
        pub fn grab(cam: &CamInfo, settle: u32) -> Result<(u32, u32, Vec<u8>), String> {
            if !media::gst_ready() {
                return Err("GStreamer not available".into());
            }
            let _lens = if !cam.front {
                LensHandle::open().map(|l| {
                    l.set_focus(LAST_FOCUS.load(Ordering::Relaxed));
                    std::thread::sleep(Duration::from_millis(50));
                    l
                })
            } else {
                None
            };
            let (mw, mh) = if cam.max.0 > 0 { cam.max } else { (1280, 960) };
            // the software ISP leaves a few columns out at the edge: try the
            // sensor's size less 8, then smaller steps
            let mut last_err = String::new();
            for (w, h) in [
                (mw.saturating_sub(4) & !3, mh.saturating_sub(4) & !1),
                (mw.saturating_sub(8) & !3, mh & !1),
                (mw.saturating_sub(16) & !3, mh.saturating_sub(8) & !1),
                ((mw / 2) & !3, (mh / 2) & !1),
                (0, 0),
            ] {
                match Self::try_size(cam, w, h, settle) {
                    Ok(f) => return Ok(f),
                    Err(e) => last_err = e,
                }
            }
            Err(last_err)
        }

        fn try_size(cam: &CamInfo, w: u32, h: u32, settle: u32) -> Result<(u32, u32, Vec<u8>), String> {
            let pipe = gst::Pipeline::new();
            let src = source(cam)?;
            let conv = make("videoconvert")?;
            let caps = make("capsfilter")?;
            let c = if w > 0 && h > 0 {
                rgba_caps(w, h)
            } else {
                gst::Caps::builder("video/x-raw").field("format", "RGBA").build()
            };
            caps.set_property("caps", c);
            let sink = gst_app::AppSink::builder().max_buffers(2).drop(true).sync(false).build();
            pipe.add_many([&src, &conv, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            gst::Element::link_many([&src, &conv, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            let stop = |p: &gst::Pipeline| {
                let _ = p.set_state(gst::State::Null);
            };
            if pipe.set_state(gst::State::Playing).is_err() {
                stop(&pipe);
                return Err(format!("{w}x{h}: did not start"));
            }
            let t0 = Instant::now();
            let mut n = 0;
            let mut got = None;
            while t0.elapsed() < Duration::from_secs(4) {
                if let Some(bus) = pipe.bus() {
                    while let Some(msg) = bus.pop() {
                        if let gst::MessageView::Error(e) = msg.view() {
                            stop(&pipe);
                            return Err(format!("{w}x{h}: {}", e.error()));
                        }
                    }
                }
                if let Some(s) = sink.try_pull_sample(gst::ClockTime::from_mseconds(200)) {
                    n += 1;
                    got = Some(s);
                    if n > settle {
                        break;
                    }
                }
            }
            let frame = got.as_ref().and_then(media::sample_rgba);
            stop(&pipe);
            frame.ok_or_else(|| format!("{w}x{h}: no frame"))
        }
    }
}
