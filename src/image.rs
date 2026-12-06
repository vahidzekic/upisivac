//! Slike: .img, .iso, .raw, .bin i iste spakovane kao .xz, .gz ili .zip.

use crate::i18n::{tr, trf};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Raw,
    Xz,
    Gz,
    Zip,
}

impl Kind {
    pub fn of(path: &Path) -> Kind {
        let n = path.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        if n.ends_with(".xz") {
            Kind::Xz
        } else if n.ends_with(".gz") || n.ends_with(".tgz") {
            Kind::Gz
        } else if n.ends_with(".zip") {
            Kind::Zip
        } else {
            Kind::Raw
        }
    }
}

#[derive(Clone, Debug)]
pub struct ImageInfo {
    pub path: PathBuf,
    pub name: String,
    pub file_size: u64,
    pub kind: Kind,
    /// ime slike u .zip arhivi
    pub inner: Option<String>,
    /// veličina posle raspakivanja, ako se zna unapred
    pub size: Option<u64>,
    pub iso: bool,
    /// ima tabelu particija / boot sektor (0x55AA na kraju prvog sektora)
    pub boot_sig: bool,
}

impl ImageInfo {
    /// Upozorenje koje treba prikazati pre upisa, ako ga ima.
    pub fn warning(&self) -> Option<String> {
        if self.boot_sig {
            return None;
        }
        Some(if self.iso {
            tr!(
                "Ova ISO slika nije „hibridna“ i verovatno se neće pokrenuti sa USB-a. Windows instalacione ISO slike na ovaj način ne rade.",
                "This ISO is not a hybrid image and probably won't boot from USB. Windows installation ISOs don't work this way."
            )
            .to_string()
        } else {
            tr!(
                "Slika nema tabelu particija ni boot sektor. Proveri da li je to prava slika diska.",
                "The image has no partition table or boot sector. Make sure it is a real disk image."
            )
            .to_string()
        })
    }
}

/// Čitač koji broji pročitane bajtove (za napredak).
struct Counting<'a, R> {
    inner: R,
    count: Option<&'a AtomicU64>,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if let Some(c) = self.count {
            c.fetch_add(n as u64, Ordering::Relaxed);
        }
        Ok(n)
    }
}

fn err_open(path: &Path, e: impl std::fmt::Display) -> String {
    trf!("Ne mogu da otvorim {}: {}", "Can't open {}: {}", path.display(), e)
}

/// Raspakovana veličina .xz fajla iz indeksa na kraju svakog toka (bez raspakivanja).
pub fn xz_size(path: &Path) -> Option<u64> {
    use std::io::{Seek, SeekFrom};
    fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut v = 0u64;
        for k in 0..9 {
            let x = *b.get(*i)?;
            *i += 1;
            v |= u64::from(x & 0x7f) << (7 * k);
            if x & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    let mut f = File::open(path).ok()?;
    let mut end = f.metadata().ok()?.len();
    let mut sum = 0u64;
    let mut word = [0u8; 4];
    while end > 0 {
        // preskoči nule između tokova (Stream Padding)
        f.seek(SeekFrom::Start(end.checked_sub(4)?)).ok()?;
        f.read_exact(&mut word).ok()?;
        if word == [0; 4] {
            end -= 4;
            continue;
        }
        let mut foot = [0u8; 12];
        f.seek(SeekFrom::Start(end.checked_sub(12)?)).ok()?;
        f.read_exact(&mut foot).ok()?;
        if &foot[10..12] != b"YZ" {
            return None;
        }
        let back = (u64::from(u32::from_le_bytes(foot[4..8].try_into().ok()?)) + 1) * 4;
        if back > (64 << 20) {
            return None;
        }
        let istart = end.checked_sub(12 + back)?;
        let mut idx = vec![0u8; back as usize];
        f.seek(SeekFrom::Start(istart)).ok()?;
        f.read_exact(&mut idx).ok()?;
        if idx[0] != 0 {
            return None;
        }
        let mut i = 1;
        let n = varint(&idx, &mut i)?;
        let mut blocks = 0u64;
        for _ in 0..n {
            let unpadded = varint(&idx, &mut i)?;
            sum += varint(&idx, &mut i)?;
            blocks += unpadded.div_ceil(4) * 4;
        }
        end = istart.checked_sub(blocks + 12)?;
    }
    Some(sum)
}

/// Otvori sliku i pozovi `f(čitač, ukupno, ime_u_arhivi)`.
/// `count` broji bajtove fajla na disku (za .zip: raspakovane bajtove), a `ukupno` je njihov zbir.
pub fn open<T>(
    path: &Path,
    count: Option<&AtomicU64>,
    f: impl FnOnce(&mut dyn Read, u64, Option<String>) -> Result<T, String>,
) -> Result<T, String> {
    let file = File::open(path).map_err(|e| err_open(path, e))?;
    let total = file.metadata().map(|m| m.len()).unwrap_or(0);
    match Kind::of(path) {
        Kind::Raw => f(&mut Counting { inner: BufReader::with_capacity(1 << 20, file), count }, total, None),
        Kind::Xz => match xz_size(path) {
            // poznata raspakovana veličina: brojimo raspakovane bajtove (tačan procenat)
            Some(size) => {
                let r = liblzma::read::XzDecoder::new_multi_decoder(BufReader::with_capacity(1 << 20, file));
                f(&mut Counting { inner: r, count }, size, None)
            }
            None => {
                let r = BufReader::with_capacity(1 << 20, Counting { inner: file, count });
                f(&mut liblzma::read::XzDecoder::new_multi_decoder(r), total, None)
            }
        },
        Kind::Gz => {
            let r = BufReader::with_capacity(1 << 20, Counting { inner: file, count });
            f(&mut flate2::read::MultiGzDecoder::new(r), total, None)
        }
        Kind::Zip => {
            let mut ar = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| err_open(path, e))?;
            let mut best: Option<(usize, u64, bool)> = None;
            for i in 0..ar.len() {
                let e = ar.by_index_raw(i).map_err(|e| err_open(path, e))?;
                if e.is_dir() {
                    continue;
                }
                let n = e.name().map(|s| s.to_lowercase()).unwrap_or_default();
                let disk = [".img", ".iso", ".raw", ".bin"].iter().any(|x| n.ends_with(x));
                let better = match best {
                    None => true,
                    Some((_, s, d)) => (disk && !d) || (disk == d && e.size() > s),
                };
                if better {
                    best = Some((i, e.size(), disk));
                }
            }
            let (i, size, _) = best.ok_or_else(|| tr!("Arhiva je prazna.", "The archive is empty.").to_string())?;
            let mut e = ar.by_index(i).map_err(|e| err_open(path, e))?;
            let name = e.name().map(|s| s.to_string()).unwrap_or_default();
            f(&mut Counting { inner: &mut e, count }, size, Some(name))
        }
    }
}

/// Pogledaj sliku: vrsta, veličina, da li ima boot sektor.
pub fn inspect(path: &Path) -> Result<ImageInfo, String> {
    let meta = std::fs::metadata(path).map_err(|e| err_open(path, e))?;
    if !meta.is_file() {
        return Err(tr!("To nije fajl.", "That is not a file.").into());
    }
    let kind = Kind::of(path);
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let (head, total, inner) = open(path, None, |r, total, inner| {
        let mut head = vec![0u8; 36 * 1024];
        let mut n = 0;
        while n < head.len() {
            match r.read(&mut head[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) => return Err(trf!("Slika je oštećena: {}", "The image is damaged: {}", e)),
            }
        }
        head.truncate(n);
        Ok((head, total, inner))
    })?;
    if head.len() < 512 {
        return Err(tr!("Slika je premala ili prazna.", "The image is too small or empty.").into());
    }
    let boot_sig = head[510] == 0x55 && head[511] == 0xAA;
    let cd001 = head.len() > 32774 && &head[32769..32774] == b"CD001";
    let lname = inner.as_deref().unwrap_or(&name).to_lowercase();
    let lname = lname.trim_end_matches(".xz").trim_end_matches(".gz").to_string();
    let size = match kind {
        Kind::Raw => Some(meta.len()),
        Kind::Zip | Kind::Xz => Some(total).filter(|_| kind != Kind::Xz || xz_size(path).is_some()),
        _ => None,
    };
    Ok(ImageInfo {
        path: path.to_path_buf(),
        name,
        file_size: meta.len(),
        kind,
        inner,
        size,
        iso: cd001 || lname.ends_with(".iso"),
        boot_sig,
    })
}
