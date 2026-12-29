//! Préférences conservées d'une fois sur l'autre : langue et affichage de la carte.
use dirscope_core::{lang, sys};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static MAP: AtomicBool = AtomicBool::new(true);

pub fn map() -> bool {
    MAP.load(Relaxed)
}

pub fn set_map(on: bool) {
    MAP.store(on, Relaxed);
    save();
}

pub fn set_english(on: bool) {
    lang::set_english(on);
    save();
}

pub fn load() {
    lang::set_english(!sys::speaks_french());
    let text = sys::data_dir().and_then(|d| std::fs::read_to_string(d.join("settings.txt")).ok()).unwrap_or_default();
    for line in text.lines() {
        match line.trim() {
            "language=fr" => lang::set_english(false),
            "language=en" => lang::set_english(true),
            "map=off" => MAP.store(false, Relaxed),
            _ => {}
        }
    }
}

/// Sans gravité en cas d'échec : la préférence vaut alors pour cette fois seulement.
fn save() {
    if let Some(d) = sys::data_dir() {
        let text = format!("language={}\nmap={}\n", lang::tr("fr", "en"), if map() { "on" } else { "off" });
        let _ = std::fs::create_dir_all(&d).and_then(|_| std::fs::write(d.join("settings.txt"), text));
    }
}
