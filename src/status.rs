//! Stanje upisa. Na macOS-u upis radi poseban proces sa administratorskim pravima,
//! pa stanje putuje kroz JSON fajl (FileSink); u prozoru se drži u memoriji (MemSink).

use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    Idle,
    Auth,
    Prepare,
    Write,
    Verify,
    Finish,
    Done,
    Failed,
    Cancelled,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Phase::Idle => "",
            Phase::Auth => tr!("Čekam dozvolu (lozinku)…", "Waiting for permission (password)…"),
            Phase::Prepare => tr!("Pripremam disk…", "Preparing the disk…"),
            Phase::Write => tr!("Upisujem…", "Writing…"),
            Phase::Verify => tr!("Proveravam upisano…", "Verifying…"),
            Phase::Finish => tr!("Završavam…", "Finishing…"),
            Phase::Done => tr!("Gotovo", "Done"),
            Phase::Failed => tr!("Greška", "Error"),
            Phase::Cancelled => tr!("Prekinuto", "Cancelled"),
        }
    }

    pub fn finished(self) -> bool {
        matches!(self, Phase::Done | Phase::Failed | Phase::Cancelled)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Status {
    pub phase: Phase,
    /// napredak faze: urađeno / ukupno (bajtovi)
    pub done: u64,
    pub total: u64,
    /// koliko je bajtova slike (raspakovano) upisano
    pub bytes: u64,
    /// sekunde od početka faze upisa
    pub secs: f64,
    /// koliko je trajao sam upis (bez provere)
    pub write_secs: f64,
    pub msg: String,
    pub verified: bool,
    pub ejected: bool,
    pub copied: Option<String>,
}

impl Status {
    pub fn fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done as f64 / self.total as f64).min(1.0) as f32 }
    }

    pub fn speed_mb(&self) -> f64 {
        if self.secs < 0.5 { 0.0 } else { self.bytes as f64 / 1e6 / self.secs }
    }
}

pub trait Sink: Send + Sync {
    fn set(&self, s: &Status);
    fn stop(&self) -> bool;
}

/// Stanje u memoriji (prozor i Windows).
pub struct MemSink {
    pub st: Arc<Mutex<Status>>,
    pub cancel: Arc<AtomicBool>,
    pub repaint: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Sink for MemSink {
    fn set(&self, s: &Status) {
        *self.st.lock().unwrap() = s.clone();
        if let Some(r) = &self.repaint {
            r();
        }
    }
    fn stop(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Stanje u JSON fajlu (pomoćni proces na macOS-u). Prekid = postoji fajl `stop`.
pub struct FileSink {
    pub path: PathBuf,
    pub stop: PathBuf,
    last: Mutex<(Instant, Phase)>,
}

impl FileSink {
    pub fn new(path: PathBuf, stop: PathBuf) -> Self {
        Self { path, stop, last: Mutex::new((Instant::now() - Duration::from_secs(1), Phase::Idle)) }
    }
}

impl Sink for FileSink {
    fn set(&self, s: &Status) {
        let mut l = self.last.lock().unwrap();
        if l.1 == s.phase && l.0.elapsed() < Duration::from_millis(250) && !s.phase.finished() {
            return;
        }
        *l = (Instant::now(), s.phase);
        let tmp = self.path.with_extension("tmp");
        if std::fs::write(&tmp, serde_json::to_vec(s).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }
    fn stop(&self) -> bool {
        self.stop.exists()
    }
}

/// Napredak u terminalu (komandna linija).
pub struct StdoutSink {
    last: Mutex<(Instant, Phase)>,
}

impl StdoutSink {
    pub fn new() -> Self {
        Self { last: Mutex::new((Instant::now() - Duration::from_secs(1), Phase::Idle)) }
    }
}

impl Sink for StdoutSink {
    fn set(&self, s: &Status) {
        let mut l = self.last.lock().unwrap();
        let changed = l.1 != s.phase;
        if !changed && l.0.elapsed() < Duration::from_millis(500) {
            return;
        }
        if changed && !matches!(l.1, Phase::Idle) {
            println!();
        }
        *l = (Instant::now(), s.phase);
        let mut out = std::io::stdout();
        if s.total > 0 && matches!(s.phase, Phase::Write | Phase::Verify) {
            let _ = write!(
                out,
                "\r{} {:5.1}%  {}  {:.0} MB/s   ",
                s.phase.label(),
                s.fraction() * 100.0,
                crate::util::size(s.bytes),
                s.speed_mb()
            );
        } else {
            let _ = write!(out, "\r{}   ", s.phase.label());
        }
        let _ = out.flush();
    }
    fn stop(&self) -> bool {
        false
    }
}
