//! macOS: diskutil za spisak diskova, upis na /dev/rdiskN.
//! Program radi kao običan korisnik. Disk otvara Apple-ov /usr/libexec/authopen
//! (pita lozinku u macOS prozoru) i šalje nam otvoren fajl deskriptor. Tako slika
//! može da bude bilo gde (i u Desktop/Downloads), a macOS ne blokira pristup disku.

use crate::disks::{self, Disk};
use crate::i18n::{tr, trf};
use crate::status::{Phase, Sink, Status};
use crate::write::{self, Job};
use plist::Value;
use std::fs::File;
use std::os::fd::FromRawFd;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

const DISKUTIL: &str = "/usr/sbin/diskutil";

fn diskutil_plist(args: &[&str]) -> Result<Value, String> {
    let out = Command::new(DISKUTIL)
        .args(args)
        .output()
        .map_err(|e| format!("diskutil: {e}"))?;
    if !out.status.success() {
        return Err(format!("diskutil {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Value::from_reader_xml(&out.stdout[..]).map_err(|e| format!("diskutil plist: {e}"))
}

fn s<'a>(d: &'a Value, k: &str) -> &'a str {
    d.as_dictionary().and_then(|d| d.get(k)).and_then(|v| v.as_string()).unwrap_or("")
}

fn b(d: &Value, k: &str) -> bool {
    d.as_dictionary().and_then(|d| d.get(k)).and_then(|v| v.as_boolean()).unwrap_or(false)
}

fn u(d: &Value, k: &str) -> u64 {
    d.as_dictionary().and_then(|d| d.get(k)).and_then(|v| v.as_unsigned_integer()).unwrap_or(0)
}

fn arr<'a>(d: &'a Value, k: &str) -> &'a [Value] {
    d.as_dictionary().and_then(|d| d.get(k)).and_then(|v| v.as_array()).map(|a| a.as_slice()).unwrap_or(&[])
}

fn whole(id: &str) -> String {
    // disk4s2 -> disk4
    let rest = id.trim_start_matches("disk");
    let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    format!("disk{n}")
}

/// Fizički diskovi na kojima je pokrenut sistem.
fn boot_disks() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(i) = diskutil_plist(&["info", "-plist", "/"]) {
        let p = s(&i, "ParentWholeDisk");
        if !p.is_empty() {
            v.push(p.to_string());
        }
        for st in arr(&i, "APFSPhysicalStores") {
            let x = s(st, "APFSPhysicalStore");
            if !x.is_empty() {
                v.push(whole(x));
            }
        }
    }
    v
}

pub fn list() -> Result<Vec<Disk>, String> {
    let l = diskutil_plist(&["list", "-plist", "external"])?;
    let boot = boot_disks();
    let test = disks::test_mode();
    let mut out = Vec::new();
    for d in arr(&l, "AllDisksAndPartitions") {
        let id = s(d, "DeviceIdentifier").to_string();
        if id.is_empty() {
            continue;
        }
        let Ok(info) = diskutil_plist(&["info", "-plist", &id]) else { continue };
        let bus = s(&info, "BusProtocol").to_string();
        let virt = s(&info, "VirtualOrPhysical");
        if bus == "Disk Image" {
            if !test {
                continue;
            }
        } else if virt == "Virtual" {
            continue; // APFS kontejneri i slično
        }
        let size = match u(&info, "TotalSize") {
            0 => u(&info, "Size"),
            n => n,
        };
        let mut name = s(&info, "MediaName").trim().to_string();
        if name.is_empty() {
            name = id.clone();
        }
        let volumes = arr(d, "Partitions")
            .iter()
            .map(|p| s(p, "VolumeName").to_string())
            .filter(|v| !v.is_empty())
            .collect();
        let internal = b(&info, "Internal");
        let blocked = if boot.contains(&id) {
            Some(tr!("na njemu je pokrenut sistem", "the system is running from it").to_string())
        } else if internal && bus != "Secure Digital" {
            Some(tr!("unutrašnji disk", "internal disk").to_string())
        } else if !(bus == "USB" || bus == "Secure Digital" || (test && bus == "Disk Image")) {
            Some(trf!("{} disk (nije USB)", "{} disk (not USB)", bus))
        } else {
            None
        };
        out.push(Disk { id, name, size, bus, volumes, blocked });
    }
    Ok(out)
}

fn run(args: &[&str]) -> Result<(), String> {
    let out = Command::new(DISKUTIL).args(args).output().map_err(|e| format!("diskutil: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let e = String::from_utf8_lossy(&out.stderr);
        let o = String::from_utf8_lossy(&out.stdout);
        Err(format!("{} {}", o.trim(), e.trim()).trim().to_string())
    }
}

/// Prva FAT particija na disku koja je montirana (posle upisa).
fn fat_mount(id: &str) -> Option<PathBuf> {
    let l = diskutil_plist(&["list", "-plist", id]).ok()?;
    for d in arr(&l, "AllDisksAndPartitions") {
        for p in arr(d, "Partitions") {
            let mp = s(p, "MountPoint");
            if mp.is_empty() {
                continue;
            }
            let pid = s(p, "DeviceIdentifier");
            if let Ok(i) = diskutil_plist(&["info", "-plist", pid]) {
                if s(&i, "FilesystemType") == "msdos" {
                    return Some(PathBuf::from(mp));
                }
            }
        }
    }
    None
}

/// Upis (radi kao root).
pub fn flash(job: &Job, sink: &dyn Sink, st: &mut Status) -> Result<(), String> {
    let id = job.disk.as_str();
    if !(id.starts_with("disk") && id.len() > 4 && id[4..].chars().all(|c| c.is_ascii_digit())) {
        return Err(trf!("Neispravan disk: {}", "Invalid disk: {}", id));
    }
    let d = disks::checked(id, job.allow_large)?;
    run(&["unmountDisk", "force", &format!("/dev/{id}")]).map_err(|e| {
        trf!(
            "Ne mogu da odmontiram disk (neki program ga koristi?): {}",
            "Can't unmount the disk (is a program using it?): {}",
            e
        )
    })?;
    st.phase = Phase::Auth;
    sink.set(st);
    let mut dev = open_disk(&format!("/dev/r{id}"))?;
    st.phase = Phase::Prepare;
    sink.set(st);
    write::write_image(&job.image, &mut dev, d.size, job.verify, sink, st)?;
    drop(dev);

    st.phase = Phase::Finish;
    sink.set(st);
    if let Some(x) = &job.extra {
        let _ = run(&["mountDisk", &format!("/dev/{id}")]);
        let t = Instant::now();
        let mp = loop {
            if let Some(m) = fat_mount(id) {
                break Some(m);
            }
            if t.elapsed() > Duration::from_secs(15) {
                break None;
            }
            std::thread::sleep(Duration::from_millis(700));
        };
        let mp = mp.ok_or_else(|| {
            tr!(
                "Slika je upisana, ali na flešu nema FAT particije na koju bih kopirao dodatni fajl.",
                "The image was written, but there is no FAT partition on the drive to copy the extra file to."
            )
            .to_string()
        })?;
        let name = x.file_name().ok_or("?")?;
        let dest = mp.join(name);
        std::fs::copy(x, &dest).map_err(|e| trf!("Ne mogu da kopiram {}: {}", "Can't copy {}: {}", x.display(), e))?;
        st.copied = Some(dest.display().to_string());
    }
    st.ejected = run(&["eject", &format!("/dev/{id}")]).is_ok();
    Ok(())
}

/// Otvori disk za čitanje i pisanje. Kao root direktno, inače preko authopen.
fn open_disk(path: &str) -> Result<File, String> {
    if unsafe { libc::geteuid() } == 0 {
        if let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(path) {
            return Ok(f);
        }
    }
    authopen(path).map_err(|e| trf!("Ne mogu da otvorim disk: {}", "Can't open the disk: {}", e))
}

/// `authopen -stdoutpipe -o O_RDWR <put>`: dobijamo fd preko SCM_RIGHTS.
fn authopen(path: &str) -> Result<File, String> {
    let mut sv = [0i32; 2];
    if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, sv.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let (ours, theirs) = (sv[0], sv[1]);
    let out = unsafe { std::process::Stdio::from_raw_fd(theirs) };
    let child = Command::new("/usr/libexec/authopen")
        .args(["-stdoutpipe", "-o", &libc::O_RDWR.to_string(), path])
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            unsafe { libc::close(ours) };
            return Err(format!("authopen: {e}"));
        }
    };
    // primi fd
    let mut byte = [0u8; 64];
    let mut cbuf = [0u64; 8];
    let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: byte.len() };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cbuf.as_mut_ptr().cast();
    msg.msg_controllen = std::mem::size_of_val(&cbuf) as _;
    let n = unsafe { libc::recvmsg(ours, &mut msg, 0) };
    let mut fd = -1;
    if n >= 0 {
        unsafe {
            let c = libc::CMSG_FIRSTHDR(&msg);
            if !c.is_null() && (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                fd = std::ptr::read_unaligned(libc::CMSG_DATA(c) as *const i32);
            }
        }
    }
    unsafe { libc::close(ours) };
    let status = child.wait().map_err(|e| e.to_string())?;
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut e, &mut err);
    }
    if fd >= 0 {
        return Ok(unsafe { File::from_raw_fd(fd) });
    }
    // authopen izlazi sa kodom != 0 i kad korisnik odustane
    if err.contains("-60006") || err.contains("canceled") || err.contains("cancelled") || status.signal().is_some() || err.trim().is_empty() {
        return Err(crate::write::NO_AUTH.into());
    }
    Err(err.trim().to_string())
}
