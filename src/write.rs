//! Upis slike na sirovi disk i provera.
//!
//! Prvi blok (sa tabelom particija) upisuje se tek na kraju, da sistem ne bi video
//! i montirao nove particije dok upis još traje.

use crate::i18n::{tr, trf};
use crate::image;
use crate::status::{Phase, Sink, Status};
use crate::util::{round_block, AlignedBuf};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use xxhash_rust::xxh3::Xxh3;

pub const CANCEL: &str = "__cancel__";
const CHUNK: usize = 4 << 20;

#[derive(Clone, Debug)]
pub struct Job {
    pub image: PathBuf,
    pub disk: String,
    pub extra: Option<PathBuf>,
    pub verify: bool,
    pub allow_large: bool,
}

fn read_full(r: &mut dyn Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn werr(e: std::io::Error) -> String {
    trf!("Greška pri upisu na disk: {}", "Error writing to the disk: {}", e)
}

fn rerr(e: std::io::Error) -> String {
    trf!("Greška pri čitanju diska: {}", "Error reading the disk: {}", e)
}

/// Isprazni keš diska. macOS: `sync_all` koristi F_FULLFSYNC, koji sirovi disk ne podržava (ENOTTY),
/// pa se koristi običan fsync.
fn sync(dev: &File) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        if unsafe { libc::fsync(dev.as_raw_fd()) } != 0 {
            let e = std::io::Error::last_os_error();
            if !matches!(e.raw_os_error(), Some(libc::ENOTTY) | Some(libc::EINVAL) | Some(libc::ENOTSUP)) {
                return Err(e);
            }
        }
        Ok(())
    }
    #[cfg(not(unix))]
    dev.sync_all()
}

/// Upiši sliku na otvoren disk (i proveri ako `verify`). `st` se ažurira i šalje u `sink`.
pub fn write_image(
    img: &Path,
    dev: &mut File,
    dev_size: u64,
    verify: bool,
    sink: &dyn Sink,
    st: &mut Status,
) -> Result<(), String> {
    let counter = AtomicU64::new(0);
    let t0 = Instant::now();
    let mut buf = AlignedBuf::new(CHUNK);
    st.phase = Phase::Write;
    st.done = 0;
    st.bytes = 0;
    sink.set(st);

    let (len, hash) = image::open(img, Some(&counter), |r, total, _| {
        st.total = total.max(1);
        let mut h = Xxh3::new();
        let mut off = 0u64;
        let mut len = 0u64;
        let mut first: Option<Vec<u8>> = None;
        loop {
            if sink.stop() {
                return Err(CANCEL.into());
            }
            let n = read_full(r, &mut buf).map_err(|e| trf!("Greška pri čitanju slike: {}", "Error reading the image: {}", e))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            len += n as u64;
            let p = round_block(n as u64) as usize;
            buf[n..p].fill(0);
            if off + p as u64 > dev_size {
                return Err(trf!(
                    "Slika je veća od diska ({} > {}).",
                    "The image is bigger than the disk ({} > {}).",
                    crate::util::size(off + p as u64),
                    crate::util::size(dev_size)
                ));
            }
            if off == 0 {
                first = Some(buf[..p].to_vec());
            } else {
                dev.seek(SeekFrom::Start(off)).map_err(werr)?;
                dev.write_all(&buf[..p]).map_err(werr)?;
            }
            off += p as u64;
            st.done = counter.load(Ordering::Relaxed);
            st.bytes = len;
            st.secs = t0.elapsed().as_secs_f64();
            sink.set(st);
        }
        if len == 0 {
            return Err(tr!("Slika je prazna.", "The image is empty.").into());
        }
        if let Some(f) = first {
            dev.seek(SeekFrom::Start(0)).map_err(werr)?;
            dev.write_all(&f).map_err(werr)?;
        }
        dev.flush().map_err(werr)?;
        Ok((len, h.digest()))
    })?;
    sync(dev).map_err(werr)?;
    st.done = st.total;
    st.write_secs = t0.elapsed().as_secs_f64();
    sink.set(st);

    if verify {
        st.phase = Phase::Verify;
        st.done = 0;
        st.total = len;
        let t1 = Instant::now();
        sink.set(st);
        dev.seek(SeekFrom::Start(0)).map_err(rerr)?;
        let mut h = Xxh3::new();
        let mut left = len;
        while left > 0 {
            if sink.stop() {
                return Err(CANCEL.into());
            }
            let want = (CHUNK as u64).min(round_block(left)) as usize;
            dev.read_exact(&mut buf[..want]).map_err(rerr)?;
            let take = (want as u64).min(left) as usize;
            h.update(&buf[..take]);
            left -= take as u64;
            st.done = len - left;
            st.bytes = st.done;
            st.secs = t1.elapsed().as_secs_f64();
            sink.set(st);
        }
        if h.digest() != hash {
            return Err(tr!(
                "Provera nije prošla: upisano se razlikuje od slike. Fleš je možda neispravan.",
                "Verification failed: the data on the disk differs from the image. The flash drive may be faulty."
            )
            .into());
        }
        st.verified = true;
    }
    st.bytes = len;
    Ok(())
}

/// Korisnik nije dao lozinku (macOS).
pub const NO_AUTH: &str = "\u{0}noauth";

/// Ceo upis na ovom računaru.
pub fn flash_here(job: &Job, sink: &dyn Sink) -> Status {
    let mut st = Status { phase: Phase::Prepare, ..Default::default() };
    sink.set(&st);
    #[cfg(target_os = "macos")]
    let r = crate::mac::flash(job, sink, &mut st);
    #[cfg(windows)]
    let r = crate::win::flash(job, sink, &mut st);
    #[cfg(not(any(target_os = "macos", windows)))]
    let r: Result<(), String> = {
        let _ = job;
        Err(tr!("Ovaj sistem još nije podržan.", "This system is not supported yet.").into())
    };
    match r {
        Ok(()) => st.phase = Phase::Done,
        Err(e) if e == NO_AUTH => {
            st.phase = Phase::Cancelled;
            st.msg = tr!("Dozvola nije data – ništa nije upisano.", "Permission was not given – nothing was written.").into();
        }
        Err(e) if e == CANCEL => {
            st.phase = Phase::Cancelled;
            st.msg = tr!(
                "Upis je prekinut. Fleš nije upotrebljiv dok ga ponovo ne upišeš ili formatiraš.",
                "Writing was cancelled. The flash drive is unusable until you write or format it again."
            )
            .into();
        }
        Err(e) => {
            st.phase = Phase::Failed;
            st.msg = e;
        }
    }
    sink.set(&st);
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::Sink;
    use std::sync::atomic::AtomicBool;

    struct T(AtomicBool);
    impl Sink for T {
        fn set(&self, _: &Status) {}
        fn stop(&self) -> bool {
            self.0.load(Ordering::Relaxed)
        }
    }

    fn data(len: usize) -> Vec<u8> {
        let mut x: u64 = 0x9e3779b97f4a7c15;
        let mut v: Vec<u8> = (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        v[510] = 0x55;
        v[511] = 0xAA;
        v
    }

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("upisivac-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn pack(d: &Path, raw: &[u8], ext: &str) -> PathBuf {
        let p = d.join(format!("slika.img{ext}"));
        match ext {
            "" => std::fs::write(&p, raw).unwrap(),
            ".xz" => {
                let mut e = liblzma::write::XzEncoder::new(File::create(&p).unwrap(), 1);
                e.write_all(raw).unwrap();
                e.finish().unwrap();
            }
            ".gz" => {
                let mut e = flate2::write::GzEncoder::new(File::create(&p).unwrap(), flate2::Compression::fast());
                e.write_all(raw).unwrap();
                e.finish().unwrap();
            }
            ".zip" => {
                let p = d.join("arhiva.zip");
                let mut z = zip::ZipWriter::new(File::create(&p).unwrap());
                z.start_file("README.txt", zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(b"hello").unwrap();
                z.start_file("os/slika.img", zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(raw).unwrap();
                z.finish().unwrap();
                return p;
            }
            _ => unreachable!(),
        }
        p
    }

    fn device(d: &Path, size: u64) -> (PathBuf, File) {
        let p = d.join("disk.bin");
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&p).unwrap();
        f.set_len(size).unwrap();
        // stari sadržaj na disku
        std::fs::write(&p, vec![0xEEu8; size as usize]).unwrap();
        (p.clone(), std::fs::OpenOptions::new().read(true).write(true).open(&p).unwrap())
    }

    #[test]
    fn writes_all_formats_and_verifies() {
        // 9 MiB + 1234 bajta: tri bloka po 4 MiB, poslednji nepun
        let raw = data(9 * 1024 * 1024 + 1234);
        for ext in ["", ".xz", ".gz", ".zip"] {
            let d = dir();
            let img = pack(&d, &raw, ext);
            let info = crate::image::inspect(&img).unwrap();
            assert!(info.boot_sig, "{ext}");
            let (p, mut dev) = device(&d, 16 * 1024 * 1024);
            let mut st = Status::default();
            write_image(&img, &mut dev, 16 * 1024 * 1024, true, &T(AtomicBool::new(false)), &mut st).unwrap();
            assert!(st.verified);
            assert_eq!(st.bytes, raw.len() as u64);
            let out = std::fs::read(&p).unwrap();
            assert_eq!(&out[..raw.len()], &raw[..], "{ext}");
            // ostatak poslednjeg bloka je nula, iza toga stari sadržaj
            let end = round_block(raw.len() as u64) as usize;
            assert!(out[raw.len()..end].iter().all(|&b| b == 0));
            assert!(out[end..].iter().all(|&b| b == 0xEE));
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn too_big_and_cancel() {
        let raw = data(6 * 1024 * 1024);
        let d = dir();
        let img = pack(&d, &raw, ".gz");
        let (_, mut dev) = device(&d, 4 * 1024 * 1024);
        let e = write_image(&img, &mut dev, 4 * 1024 * 1024, true, &T(AtomicBool::new(false)), &mut Status::default()).unwrap_err();
        assert!(e.contains("GB") || e.contains("MB"), "{e}");
        let (_, mut dev) = device(&d, 8 * 1024 * 1024);
        let e = write_image(&img, &mut dev, 8 * 1024 * 1024, true, &T(AtomicBool::new(true)), &mut Status::default()).unwrap_err();
        assert_eq!(e, CANCEL);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn iso_without_boot_sector_warns() {
        let d = dir();
        let mut raw = vec![0u8; 64 * 1024];
        raw[32769..32774].copy_from_slice(b"CD001");
        let p = d.join("win.iso");
        std::fs::write(&p, &raw).unwrap();
        let i = crate::image::inspect(&p).unwrap();
        assert!(i.iso && !i.boot_sig && i.warning().is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn xz_size_from_index() {
        let d = dir();
        let raw = data(3 * 1024 * 1024 + 123);
        let p = pack(&d, &raw, ".xz");
        assert_eq!(image::xz_size(&p), Some(raw.len() as u64));
        // dva toka sa nulama između (xz to dozvoljava)
        let one = std::fs::read(&p).unwrap();
        let mut two = one.clone();
        two.extend_from_slice(&[0u8; 8]);
        two.extend_from_slice(&one);
        let p2 = d.join("dva.img.xz");
        std::fs::write(&p2, &two).unwrap();
        assert_eq!(image::xz_size(&p2), Some(2 * raw.len() as u64));
        assert_eq!(image::inspect(&p2).unwrap().size, Some(2 * raw.len() as u64));
        std::fs::write(&p2, b"nije xz").unwrap();
        assert_eq!(image::xz_size(&p2), None);
    }
}
