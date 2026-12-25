//! Linux apps in the Store: a curated set of light GTK apps from Alpine
//! (the same repositories as the system), installed with apk by the helper
//! and opened as Wayland windows like the browser. Each one was checked
//! for armv7 on Alpine edge (02/12/2026). 0.5.9: only light apps made for
//! touch are offered; heavy ones (WebKit, GL) stay known only for removal.
//!
//! Beyond the curated list there are two more kinds of Linux apps:
//! - EXTRA: more light Alpine apps, offered under the Store's second Linux
//!   source ("Alpine extras")
//! - any other app installed on the tablet that ships a standard .desktop
//!   entry (for example a package added with `apk add` from Code): found by
//!   reading the apk database and the applications folders, so it gets its
//!   real name, icon, command and working directory, appears on the home
//!   screen and opens like the curated ones
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub struct Curated {
    pub pkg: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    pub category: &'static str,
    /// desktop file id (also the Wayland app_id)
    pub desktop: &'static str,
    pub about: &'static str,
    /// still known (to open and remove it if installed) but no longer offered:
    /// its layout does not fit a phone
    pub hidden: bool,
}

pub const CURATED: &[Curated] = &[
    Curated { pkg: "pipeline", name: "Pipeline", summary: "Search and watch YouTube videos", category: "Video", desktop: "de.schmidhuberj.tubefeeder", about: "A native touch-friendly YouTube client. Find videos, follow channels and play videos with GTK and GStreamer. No Google account required.", hidden: false },
    Curated { pkg: "chromium", name: "Chromium", summary: "Full Chrome-engine browser (Blink/V8)", category: "Internet", desktop: "chromium", about: "Full modern Chromium browser with native Wayland touch support and 100% compatibility for YouTube, Facebook, TikTok and modern web apps.", hidden: true },
    Curated { pkg: "firefox", name: "Firefox", summary: "Full Mozilla Firefox with extensions", category: "Internet", desktop: "firefox", about: "Full modern Firefox browser with native Wayland touch scrolling, uBlock Origin add-ons and full HTML5/JS web standards.", hidden: true },
    Curated { pkg: "epiphany", name: "GNOME Web", summary: "Lightweight touch browser (WebKitGTK 6)", category: "Internet", desktop: "org.gnome.Epiphany", about: "Fast, ultra-lightweight mobile touch browser (~20 MB) built on GTK4 and WebKitGTK 6.", hidden: true },
    Curated { pkg: "amberol", name: "Amberol", summary: "A small, beautiful music player", category: "Music", desktop: "io.bassi.Amberol", about: "Plays your music files with the album colors behind them. Drag a folder in, press play. Nothing else to set up.", hidden: true },
    Curated { pkg: "foliate", name: "Foliate", summary: "Read ebooks, EPUB and more", category: "Books", desktop: "com.github.johnfactotum.Foliate", about: "Reads EPUB, Mobi, FB2 and comic books, with themes, bookmarks, notes and a dictionary.", hidden: true },
    Curated { pkg: "tuba", name: "Tuba", summary: "Mastodon and the Fediverse", category: "Social", desktop: "dev.geopjr.Tuba", about: "Follow people on Mastodon and the Fediverse: timelines, replies, notifications, made for phones.", hidden: false },
    Curated { pkg: "dialect", name: "Dialect", summary: "Translate text between languages", category: "Tools", desktop: "app.drey.Dialect", about: "Translates text with free translation services, with pronunciation and history.", hidden: false },
    Curated { pkg: "gnome-console", name: "Console", summary: "A terminal for the phone", category: "Tools", desktop: "org.gnome.Console", about: "Run commands on Cheip OS, with tabs and a touch keyboard.", hidden: false },
    Curated { pkg: "gnome-chess", name: "Chess", summary: "Play chess against the phone", category: "Games", desktop: "org.gnome.Chess", about: "Chess against the computer or a friend, at several levels.", hidden: false },
    Curated { pkg: "gnome-text-editor", name: "Text Editor", summary: "Write and edit text files", category: "Tools", desktop: "org.gnome.TextEditor", about: "A simple text editor with tabs, search, dark mode and autosave.", hidden: false },
    Curated { pkg: "loupe", name: "Image Viewer", summary: "Look at photos and pictures", category: "Photos", desktop: "org.gnome.Loupe", about: "Opens photos and pictures fast, with zoom and rotate by touch.", hidden: true },
    Curated { pkg: "gnome-weather", name: "Weather", summary: "Forecast for your places", category: "Weather", desktop: "org.gnome.Weather", about: "Current conditions and the forecast by hour and by day for the places you add.", hidden: true },
    Curated { pkg: "gnome-sudoku", name: "Sudoku", summary: "The classic number puzzle", category: "Games", desktop: "org.gnome.Sudoku", about: "Sudoku at four levels, with hints, notes and a printable mode.", hidden: true },
    // made for phones (GNOME mobile / Phosh apps), in the Alpine repositories
    Curated { pkg: "warp", name: "Warp", summary: "Send files to a computer or phone", category: "Tools", desktop: "app.drey.Warp", about: "Sends files between devices with a short code, over the internet, encrypted end to end.", hidden: false },
    Curated { pkg: "flare", name: "Flare", summary: "Signal messages", category: "Social", desktop: "de.schmidhuberj.Flare", about: "An unofficial Signal client: link it to your phone's Signal and chat from here.", hidden: false },
    Curated { pkg: "dino", name: "Dino", summary: "Chat over XMPP", category: "Social", desktop: "im.dino.Dino", about: "Modern XMPP chat with encryption, group chats and file sharing.", hidden: false },
    Curated { pkg: "komikku", name: "Komikku", summary: "Read manga and comics", category: "Books", desktop: "info.febvre.Komikku", about: "Reads manga, webtoons and comics from many online sources or from files, made for phones.", hidden: false },
    Curated { pkg: "solanum", name: "Solanum", summary: "Focus timer", category: "Tools", desktop: "org.gnome.Solanum", about: "Work in short focused sessions with breaks in between, the Pomodoro way.", hidden: false },
    Curated { pkg: "gnome-mines", name: "Mines", summary: "Clear the field, mind the mines", category: "Games", desktop: "org.gnome.Mines", about: "The puzzle of the hidden mines, in small, medium and large fields.", hidden: true },
];

/// More light apps from Alpine's repositories, for the Store's second Linux
/// source. All present for armv7 in Alpine edge (checked 12/2026)
pub struct Extra {
    pub pkg: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    pub category: &'static str,
    pub about: &'static str,
}

pub const EXTRA: &[Extra] = &[
    Extra { pkg: "gnome-calculator", name: "Calculator", summary: "Maths, conversions and a history tape", category: "Tools", about: "GNOME Calculator: basic, advanced, financial and programming modes, with unit and currency conversion." },
    Extra { pkg: "gnome-clocks", name: "Clocks", summary: "Alarm, world clock, timer and stopwatch", category: "Tools", about: "Set alarms, keep clocks for other cities, and use a timer and a stopwatch." },
    Extra { pkg: "gnome-calendar", name: "Calendar", summary: "Events and reminders in one place", category: "Tools", about: "GNOME Calendar: month, week and agenda views for your local calendars and online accounts." },
    Extra { pkg: "gnome-characters", name: "Characters", summary: "Find and copy special characters and emoji", category: "Tools", about: "Search by name or draw the symbol, then copy letters, symbols and emoji for any app." },
    Extra { pkg: "gnome-font-viewer", name: "Fonts", summary: "Preview and install font files", category: "Tools", about: "Look at the fonts on the tablet and install new font files into your own fonts folder." },
    Extra { pkg: "gnome-usage", name: "Usage", summary: "See what uses the battery and memory", category: "System", about: "A simple view of battery level, memory and storage, and which apps use them the most." },
    Extra { pkg: "gnome-system-monitor", name: "System Monitor", summary: "Processes, CPU, memory and disks", category: "System", about: "See running processes and their memory, CPU load, memory and swap use, and mounted disks." },
    Extra { pkg: "baobab", name: "Disk Usage", summary: "See what takes space on the tablet", category: "System", about: "Scans folders and shows them as rings and lists, so the big files and folders stand out." },
    Extra { pkg: "file-roller", name: "Archive Manager", summary: "Open and create zip, tar and other archives", category: "Tools", about: "Browse and extract zip, tar, 7z and other archives, and create new ones from selected files." },
    Extra { pkg: "drawing", name: "Drawing", summary: "Paint and annotate pictures", category: "Photos", about: "A simple paint program: pencils, brushes, shapes and text on a picture or a blank canvas." },
    Extra { pkg: "evince", name: "Document Viewer", summary: "Read PDF and comic documents", category: "Office", about: "Opens PDF, PostScript, DjVu and comic files, with zoom, search and bookmarks." },
    Extra { pkg: "celluloid", name: "Celluloid", summary: "Video player built on MPV", category: "Video", about: "Plays local video and audio files with MPV, with a simple touch-friendly interface." },
    Extra { pkg: "rhythmbox", name: "Rhythmbox", summary: "Music player and library", category: "Music", about: "Organise your songs into a library and play them in the background with playlists and searching." },
    Extra { pkg: "fragments", name: "Fragments", summary: "BitTorrent downloads", category: "Internet", about: "A simple BitTorrent client for downloading and sharing files, with a queue and speed limits." },
    Extra { pkg: "transmission-gtk", name: "Transmission", summary: "Light BitTorrent client", category: "Internet", about: "A small BitTorrent client to download files and torrents, with a queue and per-torrent limits." },
    Extra { pkg: "gnome-authenticator", name: "Authenticator", summary: "Two-factor codes on the tablet", category: "Tools", about: "Stores TOTP and HOTP two-factor accounts in an encrypted file and shows their codes." },
    Extra { pkg: "ghex", name: "Hex Editor", summary: "Look at and edit files byte by byte", category: "Tools", about: "Opens files in hexadecimal and text views, with search and editing for small fixes." },
    Extra { pkg: "lightsoff", name: "Lights Off", summary: "Turn every light off", category: "Games", about: "The puzzle of the lights: every tap flips a light and its neighbours, turn them all off." },
    Extra { pkg: "gnome-taquin", name: "Taquin", summary: "Slide the tiles into order", category: "Games", about: "The classic sliding tile puzzle, with pictures and numbers and several board sizes." },
    Extra { pkg: "aisleriot", name: "AisleRiot", summary: "Collection of solitaire card games", category: "Games", about: "Dozens of solitaire games, including Klondike and Spider, played with touch or mouse." },
    Extra { pkg: "pcmanfm", name: "PCManFM", summary: "Light file manager", category: "Tools", about: "A quick, light file manager with tabs, bookmarks and a trash can." },
    Extra { pkg: "ristretto", name: "Ristretto", summary: "Fast picture viewer", category: "Photos", about: "A light image viewer with flip and rotate, zoom and a slideshow." },
    Extra { pkg: "gnote", name: "Gnote", summary: "Notes and wiki-style pages", category: "Tools", about: "Keep notes that link to each other, with search and formatting." },
    Extra { pkg: "gnome-maps", name: "Maps", summary: "Find places with OpenStreetMap", category: "Maps", about: "Search for places and addresses, see them on OpenStreetMap and get routes." },
];

/// A Linux app as the shell sees it: a curated one, an Alpine extra, or an
/// app found installed on the tablet
#[derive(Clone)]
pub struct App {
    /// shell id: linux.<pkg>, or linux.d.<desktop> for an app with no apk package
    pub id: String,
    /// apk package name ("" for an app only present in the user's folder)
    pub pkg: String,
    pub name: String,
    pub summary: String,
    pub category: String,
    pub about: String,
    /// desktop file id (its name without .desktop)
    pub desktop: String,
    pub icon: Option<PathBuf>,
    /// program and arguments (program resolved to an absolute path)
    pub cmd: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub installed: bool,
    pub curated: bool,
    pub extra: bool,
    pub hidden: bool,
}

pub fn shell_id(pkg: &str) -> String {
    format!("linux.{pkg}")
}

/// An apk package name as the helper accepts it (no options, no spaces)
pub fn valid_pkg(pkg: &str) -> bool {
    let mut cs = pkg.chars();
    let Some(first) = cs.next() else { return false };
    pkg.len() <= 128
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && cs.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '.' | '_' | '-'))
}

pub fn progress_file(pkg: &str) -> PathBuf {
    Path::new("/run").join(format!("cheip-linux-{pkg}.progress"))
}

// ---------- the apps list, cached ----------

struct Cache {
    stamp: u64,
    gen: u64,
    apps: Vec<App>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
static GEN: AtomicU64 = AtomicU64::new(1);

/// Rebuild the list on the next call (after an install or a removal)
pub fn invalidate() {
    GEN.fetch_add(1, Ordering::SeqCst);
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

fn user_apps_dir() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".local/share/applications"))
}

/// A cheap fingerprint of what the apps list is built from: the apk database
/// and the .desktop files (names, sizes, modification times)
fn fs_stamp() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut mark = |p: &Path, h: &mut std::collections::hash_map::DefaultHasher| {
        if let Ok(m) = std::fs::metadata(p) {
            p.to_string_lossy().hash(h);
            m.len().hash(h);
            if let Ok(t) = m.modified() {
                if let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) {
                    d.as_nanos().hash(h);
                }
            }
        }
    };
    mark(Path::new("/lib/apk/db/installed"), &mut h);
    let mut dirs = vec![PathBuf::from("/usr/share/applications")];
    if let Some(u) = user_apps_dir() {
        dirs.push(u);
    }
    for d in &dirs {
        mark(d, &mut h);
        if let Ok(rd) = std::fs::read_dir(d) {
            let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            paths.sort();
            for p in paths {
                mark(&p, &mut h);
            }
        }
    }
    h.finish()
}

/// Every known Linux app: the curated ones, the Alpine extras and the other
/// apps installed on the tablet with a .desktop entry
pub fn apps() -> Vec<App> {
    let gen = GEN.load(Ordering::SeqCst);
    let stamp = fs_stamp();
    {
        let g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = g.as_ref() {
            if c.gen == gen && c.stamp == stamp {
                return c.apps.clone();
            }
        }
    }
    let list = scan();
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(Cache { stamp, gen, apps: list.clone() });
    list
}

/// The cached list without touching the disk (rebuilt on the next apps() call
/// after invalidate())
fn cached() -> Vec<App> {
    {
        let g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = g.as_ref() {
            return c.apps.clone();
        }
    }
    apps()
}

pub fn app(id: &str) -> Option<App> {
    cached().into_iter().find(|a| a.id == id)
}

/// Program, arguments and working directory to start a Linux app
pub fn launch(id: &str) -> Option<(Vec<String>, Option<PathBuf>)> {
    let a = app(id)?;
    if a.cmd.is_empty() {
        None
    } else {
        Some((a.cmd, a.cwd))
    }
}

/// Launch a Linux app with a file or link as its argument
pub fn launch_with_arg(id: &str, arg: &str) -> Option<(Vec<String>, Option<PathBuf>)> {
    let (mut argv, cwd) = launch(id)?;
    if !arg.is_empty() {
        argv.push(arg.to_string());
    }
    Some((argv, cwd))
}

/// Kinds of files and links that can be handed to a preferred Linux app
pub const MIME_KINDS: &[&str] = &["web", "video", "audio", "image", "pdf"];

fn mime_matches(mime: &str, kind: &str) -> bool {
    let m = mime.trim().to_ascii_lowercase();
    if m.is_empty() {
        return false;
    }
    match kind {
        "web" => m.starts_with("x-scheme-handler/http") || m == "text/html" || m == "application/xhtml+xml",
        "video" => m.starts_with("video/"),
        "audio" => m.starts_with("audio/"),
        "image" => m.starts_with("image/"),
        "pdf" => m == "application/pdf",
        _ => false,
    }
}

fn app_mimes(a: &App) -> String {
    if a.desktop.is_empty() {
        return String::new();
    }
    find_desktop(&a.desktop).and_then(|p| read_desktop_at(&p)).map(|d| d.mimes).unwrap_or_default()
}

/// Installed Linux apps that declare they can open files or links of `kind`
pub fn handlers(kind: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for a in apps() {
        if !a.installed || a.hidden || a.cmd.is_empty() || a.desktop.is_empty() {
            continue;
        }
        if app_mimes(&a).split(';').any(|m| mime_matches(m, kind)) {
            out.push((a.id.clone(), a.name.clone()));
        }
    }
    out.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// Can this app open files or links of `kind`?
pub fn handler_ok(id: &str, kind: &str) -> bool {
    let Some(a) = app(id) else { return false };
    if !a.installed || a.hidden || a.cmd.is_empty() || a.desktop.is_empty() {
        return false;
    }
    app_mimes(&a).split(';').any(|m| mime_matches(m, kind))
}

/// Installed, after looking again at the apk database and the desktop files
pub fn is_installed(id: &str) -> bool {
    invalidate();
    apps().iter().any(|a| a.id == id && a.installed)
}

/// The Store's Linux rows: the curated apps that are offered (and any
/// installed hidden one), followed by the other installed apps, then the
/// Alpine extras
pub fn store_apps() -> Vec<App> {
    store_rows(apps())
}

/// The same rows without looking at the disk again (for progress updates:
/// the list was just built by apps() or refresh())
pub fn store_apps_cached() -> Vec<App> {
    store_rows(cached())
}

fn store_rows(list: Vec<App>) -> Vec<App> {
    let mut main: Vec<App> = Vec::new();
    let mut generic: Vec<App> = Vec::new();
    let mut extra: Vec<App> = Vec::new();
    for a in list {
        if a.curated {
            if !a.hidden || a.installed {
                main.push(a);
            }
        } else if a.extra {
            extra.push(a);
        } else {
            generic.push(a);
        }
    }
    generic.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    main.extend(generic);
    main.extend(extra);
    main
}

/// Installed Linux apps: (package, name), for Settings > Storage
pub fn installed_pkgs() -> Vec<(String, String)> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for a in apps() {
        if a.installed && !a.pkg.is_empty() && seen.insert(a.pkg.clone()) {
            out.push((a.pkg, a.name));
        }
    }
    out
}

/// Installed Linux apps for the home: (shell id, name, icon)
pub fn installed_apps() -> Vec<(String, String, Option<PathBuf>)> {
    let mut v: Vec<App> = apps().into_iter().filter(|a| a.installed).collect();
    // curated in their own order, extras next, then the others by name
    v.sort_by_key(|a| if a.curated { 0 } else if a.extra { 1 } else { 2 });
    v.into_iter().map(|a| (a.id, a.name, a.icon)).collect()
}

/// The Wayland app_id of a new window belongs to this installed Linux app
pub fn matches_app_id(app_id_lower: &str) -> Option<String> {
    let id = app_id_lower.trim();
    if id.is_empty() {
        return None;
    }
    let list = apps();
    // 1. the desktop file name (the usual Wayland app_id)
    if let Some(a) = list.iter().find(|a| a.installed && !a.desktop.is_empty() && a.desktop.eq_ignore_ascii_case(id)) {
        return Some(a.id.clone());
    }
    // 2. the last part of the desktop name: org.gnome.Calculator -> calculator
    if id.len() >= 4 {
        if let Some(a) = list.iter().find(|a| a.installed && !a.desktop.is_empty() && a.desktop.rsplit('.').next().is_some_and(|l| l.eq_ignore_ascii_case(id))) {
            return Some(a.id.clone());
        }
    }
    // 3. the package name, with or without the gnome- prefix
    for a in list.iter().filter(|a| a.installed && !a.pkg.is_empty()) {
        let pkg = a.pkg.to_ascii_lowercase();
        let bare = pkg.strip_prefix("gnome-").unwrap_or(pkg.as_str()).to_string();
        if id == pkg || (!bare.is_empty() && id == bare) {
            return Some(a.id.clone());
        }
        if pkg.len() >= 4 && id.contains(&pkg) {
            return Some(a.id.clone());
        }
    }
    None
}

// ---------- reading the apk database ----------

#[derive(Default)]
struct Db {
    pkgs: HashSet<String>,
    /// "usr/share/applications/<file>.desktop" -> package that owns it
    owners: HashMap<String, String>,
    /// package -> desktop file names (stems) it installs in /usr/share/applications
    desks_by_pkg: HashMap<String, Vec<String>>,
}

/// The installed packages and which package owns each .desktop file, from
/// /lib/apk/db/installed (the same text apk writes: P: package, F: folder,
/// R: file). Falls back to nothing when the file cannot be read
fn apk_db() -> Db {
    let mut db = Db::default();
    let Ok(text) = std::fs::read_to_string("/lib/apk/db/installed") else { return db };
    let mut pkg = String::new();
    let mut dir = String::new();
    for raw in text.lines() {
        if let Some(p) = raw.strip_prefix("P:") {
            pkg = p.trim().to_string();
            dir.clear();
            if !pkg.is_empty() {
                db.pkgs.insert(pkg.clone());
            }
        } else if let Some(f) = raw.strip_prefix("F:") {
            dir = f.trim().to_string();
        } else if let Some(r) = raw.strip_prefix("R:") {
            let name = r.trim();
            if dir == "usr/share/applications" && name.ends_with(".desktop") && !pkg.is_empty() {
                let rel = format!("usr/share/applications/{name}");
                db.owners.entry(rel).or_insert_with(|| pkg.clone());
                let stem = name.trim_end_matches(".desktop").to_string();
                let v = db.desks_by_pkg.entry(pkg.clone()).or_default();
                if !v.contains(&stem) {
                    v.push(stem);
                }
            }
        }
    }
    db
}

/// Of the desktop files a package installs, the one that is the app itself
/// (prefer one named like the package), else the first
fn pick_desktop(pkg: &str, stems: &[String]) -> Option<String> {
    if stems.is_empty() {
        return None;
    }
    let pkg_l = pkg.to_ascii_lowercase();
    let bare = pkg_l.strip_prefix("gnome-").unwrap_or(pkg_l.as_str()).to_string();
    let flat = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>();
    let mut best: Option<(u8, &String)> = None;
    for s in stems {
        let l = s.to_ascii_lowercase();
        let last = l.rsplit('.').next().unwrap_or(&l).to_string();
        let score = if l == pkg_l || l == bare {
            0
        } else if last == bare || last == pkg_l || flat(&l) == flat(&pkg_l) {
            1
        } else if l.contains(&pkg_l) || (!bare.is_empty() && l.contains(&bare)) {
            2
        } else {
            3
        };
        if best.as_ref().map(|(b, _)| score < *b).unwrap_or(true) {
            best = Some((score, s));
        }
    }
    best.map(|(_, s)| s.clone())
}

fn find_desktop(stem: &str) -> Option<PathBuf> {
    let f = format!("{stem}.desktop");
    let sys = Path::new("/usr/share/applications").join(&f);
    if sys.exists() {
        return Some(sys);
    }
    if let Some(u) = user_apps_dir() {
        let p = u.join(&f);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

// ---------- .desktop files and icons ----------

#[derive(Default)]
struct Desk {
    kind: String,
    name: String,
    comment: String,
    generic: String,
    icon: String,
    exec: String,
    path: String,
    categories: String,
    mimes: String,
    try_exec: String,
    only_show_in: String,
    not_show_in: String,
    terminal: bool,
    no_display: bool,
    hidden: bool,
}

/// The [Desktop Entry] group of a .desktop file (localized keys skipped)
fn parse_desktop(text: &str) -> Option<Desk> {
    let mut d = Desk::default();
    let mut in_entry = false;
    let mut seen = false;
    for raw in text.lines() {
        let l = raw.trim();
        if l.starts_with('[') && l.ends_with(']') {
            in_entry = l == "[Desktop Entry]" && !seen;
            if in_entry {
                seen = true;
            }
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = l.split_once('=') else { continue };
        let k = k.trim();
        let v = v.trim();
        if k.contains('[') {
            continue;
        }
        match k {
            "Type" => d.kind = v.to_string(),
            "Name" if d.name.is_empty() => d.name = v.to_string(),
            "Comment" if d.comment.is_empty() => d.comment = v.to_string(),
            "GenericName" if d.generic.is_empty() => d.generic = v.to_string(),
            "Icon" if d.icon.is_empty() => d.icon = v.to_string(),
            "Exec" if d.exec.is_empty() => d.exec = v.to_string(),
            "Path" if d.path.is_empty() => d.path = v.to_string(),
            "Categories" => d.categories = v.to_string(),
            "MimeType" => d.mimes = v.to_string(),
            "TryExec" if d.try_exec.is_empty() => d.try_exec = v.to_string(),
            "OnlyShowIn" => d.only_show_in = v.to_string(),
            "NotShowIn" => d.not_show_in = v.to_string(),
            "Terminal" => d.terminal = v == "true",
            "NoDisplay" => d.no_display = v == "true",
            "Hidden" => d.hidden = v == "true",
            _ => {}
        }
    }
    seen.then_some(d)
}

#[cfg(unix)]
fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(p) {
        Ok(m) => m.is_file() && m.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn is_exec(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

const PATH_DIRS: &[&str] = &["/usr/local/bin", "/usr/bin", "/bin", "/usr/local/sbin", "/usr/sbin", "/sbin"];

/// The program on the PATH (or a path of its own), if it is there and can run
fn resolve_prog(p: &str) -> Option<PathBuf> {
    if p.is_empty() {
        return None;
    }
    if p.contains('/') {
        let p = PathBuf::from(p);
        return is_exec(&p).then_some(p);
    }
    PATH_DIRS.iter().map(|d| Path::new(d).join(p)).find(|p| is_exec(p))
}

fn is_field_code(c: char) -> bool {
    matches!(c, 'f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'i' | 'c' | 'k' | 'v' | 'm')
}

/// Split an Exec= line into arguments: double quotes and backslash escapes
/// as the desktop entry spec says, field codes (%f %U %i ...) dropped, %% -> %
fn split_exec(exec: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut quote = false;
    let mut it = exec.chars().peekable();
    while let Some(c) = it.next() {
        if quote {
            match c {
                '"' => quote = false,
                '\\' => {
                    if let Some(&n) = it.peek() {
                        if matches!(n, '"' | '`' | '$' | '\\') {
                            cur.push(n);
                            it.next();
                        } else {
                            cur.push('\\');
                        }
                    }
                }
                '%' => {
                    if let Some(n) = it.peek().copied() {
                        if n == '%' {
                            cur.push('%');
                            it.next();
                        } else if is_field_code(n) {
                            it.next();
                        }
                    }
                }
                _ => cur.push(c),
            }
        } else {
            match c {
                c if c.is_whitespace() => {
                    if has {
                        out.push(std::mem::take(&mut cur));
                        has = false;
                    }
                }
                '"' => {
                    quote = true;
                    has = true;
                }
                '\\' => {
                    if let Some(n) = it.next() {
                        cur.push(n);
                        has = true;
                    }
                }
                '%' => {
                    if let Some(n) = it.peek().copied() {
                        if n == '%' {
                            cur.push('%');
                            has = true;
                            it.next();
                        } else if is_field_code(n) {
                            it.next();
                        }
                    }
                }
                _ => {
                    cur.push(c);
                    has = true;
                }
            }
        }
    }
    if has && !cur.is_empty() {
        out.push(cur);
    }
    out.retain(|t| !t.is_empty());
    out
}

/// The command line of an Exec= line, with the program as an absolute path
fn parse_exec(exec: &str) -> Option<Vec<String>> {
    let argv = split_exec(exec);
    let (prog, rest) = argv.split_first()?;
    let abs = resolve_prog(prog)?;
    let mut out = vec![abs.to_string_lossy().to_string()];
    out.extend(rest.iter().cloned());
    Some(out)
}

fn cwd_of(d: &Desk) -> Option<PathBuf> {
    let p = d.path.trim();
    if !p.is_empty() && Path::new(p).is_dir() {
        Some(PathBuf::from(p))
    } else {
        None
    }
}

/// The icon file for an Icon= value: an absolute path, or a name looked up
/// in the icon themes (biggest PNG first, then SVG, then the pixmaps)
fn find_icon(name: &str) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') {
        let p = PathBuf::from(name);
        return p.exists().then_some(p);
    }
    let mut bases: Vec<PathBuf> = vec![PathBuf::from("/usr/share/icons")];
    bases.push(PathBuf::from("/usr/share/pixmaps"));
    if let Some(h) = home_dir() {
        bases.push(h.join(".local/share/icons"));
        bases.push(h.join(".local/share/pixmaps"));
        bases.push(h.join(".icons"));
    }
    let themes = ["hicolor", "Adwaita", "gnome"];
    let png_sizes = ["256x256", "128x128", "96x96", "64x64", "48x48", "32x32", "24x24", "16x16"];
    for size in png_sizes {
        for base in &bases {
            for theme in themes {
                let p = base.join(theme).join(size).join("apps").join(format!("{name}.png"));
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    for base in &bases {
        for theme in themes {
            let p = base.join(theme).join("scalable").join("apps").join(format!("{name}.svg"));
            if p.exists() {
                return Some(p);
            }
        }
        for size in png_sizes {
            for theme in themes {
                let p = base.join(theme).join(size).join("apps").join(format!("{name}.svg"));
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    for base in &bases {
        for ext in ["png", "svg"] {
            let p = base.join(format!("{name}.{ext}"));
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// Desktops the apps we show may ask for (OnlyShowIn / NotShowIn)
const SHOW_IN: &[&str] = &["cheip", "gnome", "phosh", "sway", "wlroots", "hyprland", "ubuntu", "unity"];

fn in_list(list: &str, allowed: &[&str]) -> bool {
    list.split(';').any(|x| {
        let x = x.trim().to_ascii_lowercase();
        !x.is_empty() && allowed.contains(&x.as_str())
    })
}

fn allowed_desktop(d: &Desk) -> bool {
    if d.kind != "Application" || d.hidden || d.no_display || d.terminal {
        return false;
    }
    if !d.only_show_in.is_empty() && !in_list(&d.only_show_in, SHOW_IN) {
        return false;
    }
    if !d.not_show_in.is_empty() && in_list(&d.not_show_in, SHOW_IN) {
        return false;
    }
    if !d.try_exec.is_empty() && resolve_prog(&d.try_exec).is_none() {
        return false;
    }
    if d.categories.split(';').any(|c| c.trim().eq_ignore_ascii_case("X-WayDroid-App")) {
        return false;
    }
    let ex = d.exec.to_ascii_lowercase();
    if ex.contains("waydroid") || ex.contains("cheip-") || ex.contains("cheip/") {
        return false;
    }
    true
}

/// A friendly Store category from the desktop Categories field
fn category_of(cats: &str) -> &'static str {
    let has = |k: &str| cats.split(';').any(|c| c.trim().eq_ignore_ascii_case(k));
    if has("Game") {
        return "Games";
    }
    if has("AudioVideo") || has("Audio") || has("Video") || has("Player") || has("Recorder") || has("Music") {
        if has("Video") || has("TV") || has("Player") {
            return "Video";
        }
        return "Music";
    }
    if has("Graphics") || has("Photography") || has("Viewer") {
        return "Photos";
    }
    if has("Office") || has("WordProcessor") || has("Spreadsheet") || has("Presentation") || has("TextEditor") {
        return "Office";
    }
    if has("Network") || has("WebBrowser") || has("Email") || has("Chat") || has("InstantMessaging") || has("FileTransfer") || has("Feed") || has("Maps") {
        return "Internet";
    }
    if has("Education") || has("Science") || has("Math") {
        return "Education";
    }
    if has("System") || has("Settings") || has("Monitor") || has("Security") || has("FileTools") || has("FileManager") {
        return "System";
    }
    "Tools"
}

fn sanitize_id(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c.to_ascii_lowercase() } else { '_' }).collect()
}

// ---------- building the list ----------

fn read_desktop_at(path: &Path) -> Option<Desk> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_desktop(&text)
}

fn scan() -> Vec<App> {
    let db = apk_db();
    let mut out: Vec<App> = Vec::new();
    let mut used_stems: HashSet<String> = HashSet::new();
    let mut used_pkgs: HashSet<String> = HashSet::new();

    // 1. the curated apps (offered, or installed hidden ones)
    for c in CURATED {
        let sys = PathBuf::from(format!("/usr/share/applications/{}.desktop", c.desktop));
        let stem = if sys.exists() {
            c.desktop.to_string()
        } else {
            db.desks_by_pkg.get(c.pkg).and_then(|v| pick_desktop(c.pkg, v)).unwrap_or_else(|| c.desktop.to_string())
        };
        let desk = find_desktop(&stem).and_then(|p| read_desktop_at(&p));
        let installed = db.pkgs.contains(c.pkg) || sys.exists();
        let cmd = desk.as_ref().and_then(|d| parse_exec(&d.exec)).unwrap_or_default();
        let icon = desk
            .as_ref()
            .map(|d| if d.icon.is_empty() { stem.clone() } else { d.icon.clone() })
            .and_then(|n| find_icon(&n));
        let cwd = desk.as_ref().and_then(cwd_of);
        out.push(App {
            id: shell_id(c.pkg),
            pkg: c.pkg.to_string(),
            name: c.name.to_string(),
            summary: c.summary.to_string(),
            category: c.category.to_string(),
            about: c.about.to_string(),
            desktop: stem.clone(),
            icon,
            cmd,
            cwd,
            installed,
            curated: true,
            extra: false,
            hidden: c.hidden,
        });
        used_stems.insert(stem.to_ascii_lowercase());
        used_stems.insert(c.desktop.to_ascii_lowercase());
        used_pkgs.insert(c.pkg.to_string());
    }

    // 2. the Alpine extras
    for e in EXTRA {
        let stem = db.desks_by_pkg.get(e.pkg).and_then(|v| pick_desktop(e.pkg, v));
        let desk = stem.as_ref().and_then(|s| find_desktop(s)).and_then(|p| read_desktop_at(&p));
        let installed = db.pkgs.contains(e.pkg) || desk.is_some();
        let cmd = desk.as_ref().and_then(|d| parse_exec(&d.exec)).unwrap_or_default();
        let icon = desk
            .as_ref()
            .and_then(|d| find_icon(if d.icon.is_empty() { e.pkg } else { d.icon.as_str() }))
            .or_else(|| find_icon(e.pkg));
        let cwd = desk.as_ref().and_then(cwd_of);
        out.push(App {
            id: shell_id(e.pkg),
            pkg: e.pkg.to_string(),
            name: e.name.to_string(),
            summary: e.summary.to_string(),
            category: e.category.to_string(),
            about: e.about.to_string(),
            desktop: stem.clone().unwrap_or_default(),
            icon,
            cmd,
            cwd,
            installed,
            curated: false,
            extra: true,
            hidden: false,
        });
        used_pkgs.insert(e.pkg.to_string());
        if let Some(s) = stem {
            used_stems.insert(s.to_ascii_lowercase());
        }
    }

    // 3. any other app installed on the tablet with a .desktop entry: the
    // user's own folder first (it can override a system file of the same
    // name), then /usr/share/applications, where only files owned by an
    // installed apk package count (plus user entries with no package)
    let mut seen: HashSet<String> = used_stems;
    let mut dirs: Vec<(PathBuf, bool)> = Vec::new();
    if let Some(u) = user_apps_dir() {
        dirs.push((u, true));
    }
    dirs.push((PathBuf::from("/usr/share/applications"), false));
    let mut generic: Vec<App> = Vec::new();
    for (dir, is_user) in &dirs {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("desktop"))
            .collect();
        files.sort();
        for path in files {
            let Some(fname) = path.file_name().map(|s| s.to_string_lossy().to_string()) else { continue };
            let Some(stem) = fname.strip_suffix(".desktop").map(str::to_string) else { continue };
            let lower = stem.to_ascii_lowercase();
            if seen.contains(&lower) {
                continue;
            }
            // Cheip's own launchers and the Android / system bridge entries
            if lower.starts_with("waydroid.")
                || lower.starts_with("cheip-")
                || lower.starts_with("cheip.")
                || lower.starts_with("postmarketos")
                || lower.starts_with("pmos")
                || lower.starts_with("avahi-")
                || lower.starts_with("nm-")
                || lower.starts_with("org.freedesktop.")
                || lower.starts_with("org.gnome.settings")
            {
                continue;
            }
            // a user file with this name shadows the system one, even if hidden
            seen.insert(lower);
            let owner = if *is_user {
                String::new()
            } else {
                db.owners.get(&format!("usr/share/applications/{fname}")).cloned().unwrap_or_default()
            };
            if !is_user && owner.is_empty() {
                continue;
            }
            if !owner.is_empty() && used_pkgs.contains(&owner) {
                continue;
            }
            if !owner.is_empty() && generic.iter().any(|a| a.pkg == owner) {
                continue;
            }
            let Some(d) = read_desktop_at(&path) else { continue };
            if !allowed_desktop(&d) {
                continue;
            }
            let Some(cmd) = parse_exec(&d.exec) else { continue };
            let category = category_of(&d.categories);
            let name = if d.name.is_empty() { stem.clone() } else { d.name.clone() };
            let summary = if !d.comment.is_empty() {
                d.comment.clone()
            } else if !d.generic.is_empty() {
                d.generic.clone()
            } else {
                name.clone()
            };
            let about = if !d.comment.is_empty() {
                d.comment.clone()
            } else if !d.generic.is_empty() {
                d.generic.clone()
            } else {
                format!("{name} app")
            };
            let icon_name = if d.icon.is_empty() { stem.clone() } else { d.icon.clone() };
            let cwd = cwd_of(&d);
            let id = if !owner.is_empty() { shell_id(&owner) } else { format!("linux.d.{}", sanitize_id(&stem)) };
            if out.iter().any(|a| a.id == id) || generic.iter().any(|a| a.id == id) {
                continue;
            }
            generic.push(App {
                id,
                pkg: owner,
                name,
                summary,
                category: category.to_string(),
                about,
                desktop: stem,
                icon: find_icon(&icon_name),
                cmd,
                cwd,
                installed: true,
                curated: false,
                extra: false,
                hidden: false,
            });
        }
    }
    generic.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out.extend(generic);
    out
}
