//! Aspetto: tema chiaro e scuro, sfondo, palette, forme e pacchetti icone.

use crate::controller::{push_apps, push_toggles, toast, Shared, State};
use crate::with;
use crate::*;
use chrono::{Datelike, Local, Timelike};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

thread_local! {
    static PHOTOS: RefCell<Vec<(String, PathBuf)>> = const { RefCell::new(Vec::new()) };
}

pub fn is_dark(mode: i32) -> bool {
    match mode {
        0 => true,
        1 => false,
        _ => crate::style::auto_dark(Local::now().hour()),
    }
}

/// Number of built-in wallpapers (Style.wallpapers)
pub fn wallpaper_count() -> i32 {
    11
}

/// True while the scheduled "night" period is active: the Auto theme schedule
/// picked in Wallpaper & home (time of day 19:00-07:00, sunset to sunrise, or
/// the default automatic hours when none was chosen)
fn night_now(st: &State) -> bool {
    let now = Local::now();
    let mins = now.hour() as i32 * 60 + now.minute() as i32;
    match st.store.data.prefs.get("auto_theme").map(|v| v.as_str()) {
        Some("time") => !(7 * 60..19 * 60).contains(&mins),
        Some("sunset") => {
            let sun = crate::ctl_weather::current_latlon()
                .and_then(|(la, lo)| crate::night::sun_times(la, lo, now.ordinal(), now.offset().local_minus_utc() / 60))
                .unwrap_or((7 * 60, 19 * 60 + 30));
            crate::night::inside(mins, sun.0, sun.1)
        }
        _ => crate::style::auto_dark(now.hour()),
    }
}

fn theme_dark(st: &State) -> bool {
    let c = &st.store.data.style;
    c.scheme == crate::style::AMOLED
        || match c.theme_mode {
            0 => true,
            1 => false,
            _ => night_now(st),
        }
}

/// Automatic theme and wallpaper: called from the 30 s timer, does nothing
/// (and saves nothing) unless one of the two automatic choices is set
pub fn auto_tick(ui: &AppWindow) {
    let Some(st) = crate::controller::shared() else { return };
    let (want_dark, auto_wall, wall_cur, has_saved) = {
        let Ok(s) = st.try_borrow() else { return };
        let p = &s.store.data.prefs;
        (
            theme_dark(&s),
            p.get("auto_wall").cloned().unwrap_or_else(|| "off".into()),
            s.store.data.style.wallpaper,
            p.contains_key("wall_before_auto"),
        )
    };
    // Auto dark/light theme: only while the theme itself is set to Auto
    if ui.global::<Style>().get_theme_mode() == 2 && ui.global::<Theme>().get_dark() != want_dark {
        if let Ok(mut s) = st.try_borrow_mut() {
            apply_from(ui, &s);
            sync_dark_toggle(ui, &mut s);
        }
    }
    // Scheduled wallpaper: use the chosen wallpaper during the night period,
    // put the previous one back when the day period starts
    // the preference stores the choice index in the list (1 = Petal, the first
    // built-in wallpaper), so the wallpaper number is one less
    if let Ok(sel) = auto_wall.parse::<i32>() {
        let idx = sel - 1;
        if sel >= 1 && idx < wallpaper_count() {
            if want_dark {
                if wall_cur != idx {
                    if let Ok(mut s) = st.try_borrow_mut() {
                        if !s.store.data.prefs.contains_key("wall_before_auto") {
                            let cur = s.store.data.style.wallpaper.to_string();
                            s.store.data.prefs.insert("wall_before_auto".into(), cur);
                            s.store.save();
                        }
                    }
                    ui.global::<Style>().invoke_set_wallpaper(idx);
                }
            } else if has_saved {
                let prev = {
                    let Ok(mut s) = st.try_borrow_mut() else { return };
                    let p = s.store.data.prefs.remove("wall_before_auto").unwrap_or_default();
                    s.store.save();
                    p.parse::<i32>().unwrap_or(0)
                };
                ui.global::<Style>().invoke_set_wallpaper(prev);
            }
        }
    } else if has_saved {
        // Auto wallpaper switched off: restore the wallpaper from before
        let prev = {
            let Ok(mut s) = st.try_borrow_mut() else { return };
            let p = s.store.data.prefs.remove("wall_before_auto").unwrap_or_default();
            s.store.save();
            p.parse::<i32>().unwrap_or(0)
        };
        ui.global::<Style>().invoke_set_wallpaper(prev);
    }
}

/// Refresh available photos from ~/Pictures, ~/Downloads, ~/DCIM for custom Home & Lock wallpapers
pub fn refresh_photos(ui: &AppWindow) {
    let list = crate::style::scan_user_photos();
    let labels: Vec<SharedString> = list.iter().map(|(l, _)| SharedString::from(l.as_str())).collect();
    PHOTOS.with(|p| *p.borrow_mut() = list);
    ui.global::<Style>().set_photo_choices(ModelRc::new(VecModel::from(labels)));
}

fn photo_path(label: &str) -> Option<PathBuf> {
    PHOTOS.with(|p| p.borrow().iter().find(|(l, _)| l == label).map(|(_, path)| path.clone()))
}

/// Applica allo schermo l'aspetto salvato
pub fn apply_from(ui: &AppWindow, st: &State) {
    let c = &st.store.data.style;
    let g = ui.global::<Style>();
    // source() reads the scheme (AMOLED takes the Lumia colours)
    g.set_scheme(c.scheme);
    crate::style::apply(ui, theme_dark(st), c.wallpaper, c.palette, c.scheme);
    g.set_theme_mode(c.theme_mode);
    g.set_wallpaper(c.wallpaper);
    g.set_palette(c.palette);
    g.set_scheme(c.scheme);
    g.set_icon_shape(c.icon_shape);
    g.set_icon_pack(c.icon_pack);
    g.set_custom_home_name("".into());
    if let Some(p) = st.store.data.prefs.get("wall_home").filter(|v| !v.is_empty()) {
        crate::style::apply_custom_home(ui, Path::new(p));
    }
    let lock_p = st.store.data.prefs.get("wall_lock").filter(|v| !v.is_empty()).map(Path::new);
    crate::style::apply_custom_lock(ui, lock_p);
}

fn sync_dark_toggle(ui: &AppWindow, st: &mut State) {
    let dark = theme_dark(st);
    if let Some(t) = st.toggles.iter_mut().find(|t| t.id == "dark") {
        t.on = dark;
    }
    push_toggles(ui, st);
}

pub fn wire(ui: &AppWindow, st: &Shared) {
    {
        let mut s = st.borrow_mut();
        apply_from(ui, &s);
        sync_dark_toggle(ui, &mut s);
    }
    refresh_photos(ui);
    let g = ui.global::<Style>();
    macro_rules! setter {
        ($cb:ident, $field:ident, $apps:expr) => {
            g.$cb(with!(ui, st, |ui, s, v| {
                s.store.data.style.$field = v;
                if stringify!($field) == "wallpaper" {
                    s.store.data.style.palette = 0;
                    s.store.data.prefs.remove("wall_home");
                }
                s.store.save();
                apply_from(&ui, &s);
                sync_dark_toggle(&ui, &mut s);
                if $apps {
                    push_apps(&ui, &s);
                }
            }));
        };
    }
    setter!(on_set_theme, theme_mode, false);
    setter!(on_set_wallpaper, wallpaper, false);
    setter!(on_set_palette, palette, false);
    setter!(on_set_scheme, scheme, false);
    setter!(on_set_icon_shape, icon_shape, false);
    setter!(on_set_icon_pack, icon_pack, true);

    g.on_pick_photo({
        let w = ui.as_weak();
        let st = st.clone();
        move |which| {
            let Some(ui) = w.upgrade() else { return };
            let title = if which == 0 { "Choose Home wallpaper" } else { "Choose Lock screen wallpaper" };
            let w2 = ui.as_weak();
            let st2 = st.clone();
            crate::ctl_pick::ask_image(&ui, title, move |picked| {
                let Some(path) = picked else { return };
                let Some(ui) = w2.upgrade() else { return };
                let mut s = st2.borrow_mut();
                if which == 0 {
                    s.store.data.prefs.insert("wall_home".into(), path);
                    s.store.save();
                    apply_from(&ui, &s);
                    toast(&ui, "Home wallpaper updated");
                } else {
                    s.store.data.prefs.insert("wall_lock".into(), path);
                    s.store.save();
                    apply_from(&ui, &s);
                    toast(&ui, "Lock screen wallpaper updated");
                }
            });
        }
    });
    g.on_refresh_photos({
        let w = ui.as_weak();
        move || {
            if let Some(ui) = w.upgrade() {
                refresh_photos(&ui);
                let n = PHOTOS.with(|p| p.borrow().len());
                toast(&ui, &format!("Found {n} photo(s)"));
            }
        }
    });
    g.on_set_home_photo(with!(ui, st, |ui, s, label| {
        let Some(path) = photo_path(label.as_str()) else {
            toast(&ui, "Photo not found, tap Refresh");
            return;
        };
        s.store.data.prefs.insert("wall_home".into(), path.to_string_lossy().to_string());
        s.store.save();
        apply_from(&ui, &s);
        toast(&ui, "Home wallpaper updated");
    }));
    g.on_set_lock_photo(with!(ui, st, |ui, s, label| {
        let Some(path) = photo_path(label.as_str()) else {
            toast(&ui, "Photo not found, tap Refresh");
            return;
        };
        s.store.data.prefs.insert("wall_lock".into(), path.to_string_lossy().to_string());
        s.store.save();
        apply_from(&ui, &s);
        toast(&ui, "Lock screen wallpaper updated");
    }));
    g.on_clear_custom_wall(with!(ui, st, |ui, s, which| {
        if which == 0 {
            s.store.data.prefs.remove("wall_home");
            toast(&ui, "Home wallpaper reset to built-in");
        } else {
            s.store.data.prefs.remove("wall_lock");
            toast(&ui, "Lock screen now matches Home wallpaper");
        }
        s.store.save();
        apply_from(&ui, &s);
    }));
}
