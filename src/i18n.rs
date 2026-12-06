//! Dva jezika: srpski (latinica) i engleski. Jezik se bira po jeziku sistema, a može da se promeni u prozoru.

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_english(v: bool) {
    ENGLISH.store(v, Ordering::Relaxed);
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// Srpski za sisteme na srpskom, hrvatskom, bosanskom i crnogorskom, inače engleski.
pub fn detect() {
    let en = match sys_locale::get_locale() {
        Some(l) => {
            let l = l.to_lowercase();
            !["sr", "hr", "bs", "sh", "me", "cnr"].iter().any(|p| l.starts_with(p))
        }
        None => true,
    };
    set_english(en);
}

/// `tr!("srpski", "English")`
macro_rules! tr {
    ($sr:expr, $en:expr) => {
        if $crate::i18n::english() { $en } else { $sr }
    };
}

/// `trf!("Upisano {}", "Written {}", x)`
macro_rules! trf {
    ($sr:literal, $en:literal $(, $a:expr)* $(,)?) => {
        if $crate::i18n::english() { format!($en $(, $a)*) } else { format!($sr $(, $a)*) }
    };
}

pub(crate) use tr;
pub(crate) use trf;
