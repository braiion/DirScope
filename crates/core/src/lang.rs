//! Langue des textes affichés : français ou anglais. Chaque texte porte ses deux versions, côte à côte.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_english(on: bool) {
    ENGLISH.store(on, Relaxed);
}

pub fn english() -> bool {
    ENGLISH.load(Relaxed)
}

pub fn tr<T>(fr: T, en: T) -> T {
    if english() {
        en
    } else {
        fr
    }
}

/// Comme `format!`, avec les deux versions du texte.
#[macro_export]
macro_rules! tf {
    ($fr:literal, $en:literal $($arg:tt)*) => {
        if $crate::lang::english() { format!($en $($arg)*) } else { format!($fr $($arg)*) }
    };
}
