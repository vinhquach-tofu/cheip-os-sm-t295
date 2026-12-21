//! Extra Android source in the Store: more free apps from F-Droid beyond the
//! Cheip picks of catalog.json. The list lives in the shell (no server of our
//! own to keep up): the APK is resolved from F-Droid's own small package API
//! and downloaded from f-droid.org when the user taps Install, and the icon
//! is fetched from F-Droid and cached on the card.
//!
//! Each one was checked in F-Droid's index (12/2026): free license, minSdk
//! 28 or lower, armeabi-v7a or no native code, so it runs in Android on the
//! SM-T295 (Waydroid). Sizes are those of that index. No telephony apps: the
//! tablet's Android has no modem, so calls and SMS cannot work there.
use serde::Deserialize;
use std::time::Duration;

pub struct FdApp {
    /// Android package name (app id in the shell, and the URL part)
    pub id: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub license: &'static str,
    /// APK size in bytes from F-Droid's index (shown as the download size)
    pub size: u64,
}

pub const FDROID: &[FdApp] = &[
    FdApp {
        id: "org.fossify.calendar",
        name: "Fossify Calendar",
        summary: "Simple calendar with events and reminders",
        category: "Productivity",
        description: "A clean, ad-free calendar with day, week, month and agenda views. Events can repeat and remind you, and calendars stored on the device work without any account.",
        license: "GPL-3.0",
        size: 7_828_441,
    },
    FdApp {
        id: "org.fossify.contacts",
        name: "Fossify Contacts",
        summary: "Simple contacts, stored on the device",
        category: "Productivity",
        description: "A clean address book with search, groups and favourites. It edits the contacts stored on the device and can import and export vCard files; no account is needed.",
        license: "GPL-3.0",
        size: 8_602_985,
    },
    FdApp {
        id: "org.fossify.notes",
        name: "Fossify Notes",
        summary: "Notes, checklists and reminders",
        category: "Productivity",
        description: "Write notes, to-do lists and checklists, keep private ones behind a password or fingerprint, and search through them. Notes stay on the device.",
        license: "GPL-3.0",
        size: 9_528_948,
    },
    FdApp {
        id: "org.fossify.clock",
        name: "Fossify Clock",
        summary: "Alarm clock, timer and stopwatch",
        category: "Tools",
        description: "Set alarms with their own days and sounds, use a timer and a stopwatch with laps, and keep clocks for other cities. A simple, ad-free clock.",
        license: "GPL-3.0",
        size: 9_110_265,
    },
    FdApp {
        id: "org.fossify.math",
        name: "Fossify Math",
        summary: "A clean calculator for everyday maths",
        category: "Tools",
        description: "A simple, ad-free calculator with a history of your sums, percentages and parentheses. Large buttons that are easy to hit.",
        license: "GPL-3.0",
        size: 7_047_681,
    },
    FdApp {
        id: "org.fossify.voicerecorder",
        name: "Fossify Voice Recorder",
        summary: "Record voice memos",
        category: "Tools",
        description: "Records sound from the microphone, shows the waveform while recording and keeps the recordings on the device, where they can be renamed, shared and deleted.",
        license: "GPL-3.0",
        size: 7_309_028,
    },
    FdApp {
        id: "org.fossify.filemanager",
        name: "Fossify File Manager",
        summary: "Browse and manage files",
        category: "Tools",
        description: "Browse the storage Android sees, copy, move, rename, zip and delete files, and open them with other apps. Has tabs, sorting and a small text editor.",
        license: "GPL-3.0",
        size: 10_033_818,
    },
    FdApp {
        id: "me.zhanghai.android.files",
        name: "Material Files",
        summary: "A modern Material Design file manager",
        category: "Tools",
        description: "A clean file manager with tabs, archive support and a Material Design interface. Reads the storage Android sees and opens files with other apps.",
        license: "GPL-3.0",
        size: 10_944_578,
    },
    FdApp {
        id: "com.github.ashutoshgngwr.noice",
        name: "Noice",
        summary: "Relaxing sounds to sleep or focus",
        category: "Music & podcasts",
        description: "Plays loops of rain, waves, wind and other ambient sounds, alone or mixed together, with a timer that fades them out. Works offline.",
        license: "GPL-3.0",
        size: 5_100_016,
    },
    FdApp {
        id: "dev.leonlatsch.photok",
        name: "Photok",
        summary: "Encrypted gallery for private photos",
        category: "Photos",
        description: "Photok keeps photos and videos encrypted with AES-256 on the device and hidden from the normal gallery, behind a password. Import from the gallery and export back when needed.",
        license: "Apache-2.0",
        size: 15_338_677,
    },
    FdApp {
        id: "com.kunzisoft.keepass.libre",
        name: "KeePassDX",
        summary: "KeePass password manager",
        category: "Security",
        description: "Reads and edits KeePass (.kdbx) databases, with groups, icons and a strong password generator. Your passwords stay in an encrypted file you choose.",
        license: "GPL-3.0",
        size: 16_349_242,
    },
    FdApp {
        id: "org.sufficientlysecure.keychain",
        name: "OpenKeychain",
        summary: "OpenPGP encryption for messages and files",
        category: "Security",
        description: "Manages OpenPGP keys, encrypts and decrypts messages and files, and signs other people's keys. Works with mail and chat apps that support OpenPGP.",
        license: "GPL-3.0",
        size: 12_043_256,
    },
    FdApp {
        id: "de.dennisguse.opentracks",
        name: "OpenTracks",
        summary: "Record GPS tracks and workouts",
        category: "Maps",
        description: "Records walks, runs and bike rides with distance, speed and altitude, shows them on a map and exports them to GPX or KML. Needs a GPS fix to record.",
        license: "Apache-2.0",
        size: 11_043_030,
    },
    FdApp {
        id: "com.tughi.aggregator",
        name: "Aggregator",
        summary: "RSS and Atom news reader",
        category: "Reading",
        description: "A light feed reader: subscribe to news sites and blogs with RSS or Atom, read offline and mark what you have already read.",
        license: "GPL-3.0",
        size: 6_829_388,
    },
];

#[derive(Deserialize)]
struct PkgApi {
    #[serde(rename = "suggestedVersionCode", default)]
    suggested: u64,
    #[serde(default)]
    packages: Vec<PkgVer>,
}

#[derive(Deserialize)]
struct PkgVer {
    #[serde(rename = "versionCode")]
    code: u64,
    #[serde(rename = "versionName", default)]
    version: String,
}

pub struct Resolved {
    pub url: String,
    pub version: String,
}

/// The newest APK of an F-Droid app: ask F-Droid's small package API for the
/// suggested version, the file is then <pkg>_<versionCode>.apk in its repo
pub fn resolve(pkg: &str) -> Option<Resolved> {
    if pkg.is_empty() || !pkg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_')) {
        return None;
    }
    let api = format!("https://f-droid.org/api/v1/packages/{pkg}");
    let r = ureq::get(&api).timeout(Duration::from_secs(20)).call().ok()?;
    let j: PkgApi = r.into_json().ok()?;
    let v = j.packages.iter().find(|v| v.code == j.suggested).or_else(|| j.packages.iter().max_by_key(|v| v.code))?;
    Some(Resolved { url: format!("https://f-droid.org/repo/{pkg}_{}.apk", v.code), version: v.version.clone() })
}

/// The app's icon in F-Droid's repository
pub fn icon_url(pkg: &str) -> String {
    format!("https://f-droid.org/repo/{pkg}/en-US/icon.png")
}
