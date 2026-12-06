//! Spisak spoljnih diskova na koje sme da se upisuje.

use crate::i18n::trf;
use serde::{Deserialize, Serialize};

/// Diskovi veći od ovoga se ne nude dok korisnik to izričito ne dozvoli.
pub const LARGE: u64 = 256_000_000_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Disk {
    /// macOS: "disk4", Windows: broj diska "2"
    pub id: String,
    pub name: String,
    pub size: u64,
    pub bus: String,
    pub volumes: Vec<String>,
    /// razlog zašto se na ovaj disk ne sme upisivati
    pub blocked: Option<String>,
}

impl Disk {
    pub fn large(&self) -> bool {
        self.size > LARGE
    }

    pub fn label(&self) -> String {
        let mut s = format!("{}  ·  {}", self.name, crate::util::size(self.size));
        if !self.volumes.is_empty() {
            s.push_str(&format!("  ·  {}", self.volumes.join(", ")));
        }
        s
    }
}

/// Probni režim (UPISIVAC_TEST=1): dozvoljava i virtuelne diskove (macOS disk image, Windows VHD).
pub fn test_mode() -> bool {
    std::env::var_os("UPISIVAC_TEST").is_some_and(|v| !v.is_empty() && v != "0")
}

pub fn list() -> Result<Vec<Disk>, String> {
    #[cfg(target_os = "macos")]
    return crate::mac::list();
    #[cfg(windows)]
    return crate::win::list();
    #[cfg(not(any(target_os = "macos", windows)))]
    Ok(vec![])
}

/// Nađi disk i proveri da sme da se upisuje na njega.
pub fn checked(id: &str, allow_large: bool) -> Result<Disk, String> {
    let d = list()?
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| trf!("Disk {} nije pronađen. Da li je fleš izvađen?", "Disk {} was not found. Was the drive removed?", id))?;
    if let Some(r) = &d.blocked {
        return Err(trf!("Na disk {} se ne sme upisivati: {}", "Disk {} can't be written: {}", d.name, r));
    }
    if d.large() && !allow_large {
        return Err(trf!(
            "Disk {} je veći od 256 GB. Uključi „Prikaži i velike diskove“ ako si siguran.",
            "Disk {} is larger than 256 GB. Turn on “Show large disks” if you are sure.",
            d.name
        ));
    }
    Ok(d)
}
