//! macOS: diskutil za spisak diskova, upis na /dev/rdiskN.
//! Prozor radi kao običan korisnik; upis radi isti program pokrenut sa `--helper`
//! preko osascript "with administrator privileges" (korisnik upiše lozinku u macOS prozor).

use crate::disks::{self, Disk};
use crate::i18n::{english, tr, trf};
use crate::status::{FileSink, MemSink, Phase, Sink, Status};
use crate::write::{self, Job};
use plist::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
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
    let mut dev = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/r{id}"))
        .map_err(|e| trf!("Ne mogu da otvorim disk: {}", "Can't open the disk: {}", e))?;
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

/// `upisivac --helper <status.json> <slika> <disk> <dodatni|""> <provera 0/1> <veliki 0/1> <en 0/1>`
pub fn helper_main(a: &[String]) -> i32 {
    if a.len() < 7 {
        eprintln!("--helper: nedostaju argumenti");
        return 2;
    }
    crate::i18n::set_english(a[6] == "1");
    let status = PathBuf::from(&a[0]);
    let sink = FileSink::new(status.clone(), status.with_file_name("stop"));
    let job = Job {
        image: PathBuf::from(&a[1]),
        disk: a[2].clone(),
        extra: if a[3].is_empty() { None } else { Some(PathBuf::from(&a[3])) },
        verify: a[4] == "1",
        allow_large: a[5] == "1",
    };
    let st = write::flash_here(&job, &sink);
    if st.phase == Phase::Done { 0 } else { 1 }
}

fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn asq(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Pokreni upis sa administratorskim pravima i prati ga (iz prozora).
pub fn run_elevated(job: &Job, sink: &MemSink) -> Status {
    let mut st = Status { phase: Phase::Auth, ..Default::default() };
    sink.set(&st);
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            st.phase = Phase::Failed;
            st.msg = e.to_string();
            sink.set(&st);
            return st;
        }
    };
    let dir = std::env::temp_dir().join(format!("upisivac-{}-{}", std::process::id(), Instant::now().elapsed().as_nanos()));
    let _ = std::fs::create_dir_all(&dir);
    let status = dir.join("status.json");
    let stop = dir.join("stop");
    let p = |x: &Path| x.display().to_string();
    let args = [
        p(&exe),
        "--helper".into(),
        p(&status),
        p(&job.image),
        job.disk.clone(),
        job.extra.as_deref().map(p).unwrap_or_default(),
        if job.verify { "1" } else { "0" }.into(),
        if job.allow_large { "1" } else { "0" }.into(),
        if english() { "1" } else { "0" }.into(),
    ];
    let cmd = args.iter().map(|a| shq(a)).collect::<Vec<_>>().join(" ");
    let prompt = tr!(
        "Upisivač traži dozvolu da upiše sliku na USB disk.",
        "Upisivač needs permission to write the image to the USB drive."
    );
    let script = format!(
        "do shell script \"{}\" with prompt \"{}\" with administrator privileges",
        asq(&cmd),
        asq(prompt)
    );
    let child = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            st.phase = Phase::Failed;
            st.msg = format!("osascript: {e}");
            sink.set(&st);
            return st;
        }
    };
    let read = |st: &mut Status| {
        if let Ok(b) = std::fs::read(&status) {
            if let Ok(s) = serde_json::from_slice::<Status>(&b) {
                *st = s;
                return true;
            }
        }
        false
    };
    loop {
        if sink.cancel.load(Ordering::Relaxed) && !stop.exists() {
            let _ = std::fs::write(&stop, b"1");
        }
        if read(&mut st) {
            sink.set(&st);
        }
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut e, &mut err);
    }
    read(&mut st);
    if !st.phase.finished() {
        if err.contains("-128") {
            st.phase = Phase::Cancelled;
            st.msg = tr!("Dozvola nije data – ništa nije upisano.", "Permission was not given – nothing was written.").into();
        } else {
            st.phase = Phase::Failed;
            st.msg = if err.trim().is_empty() { tr!("Pomoćni proces je stao.", "The helper process stopped.").into() } else { err.trim().to_string() };
        }
    }
    sink.set(&st);
    let _ = std::fs::remove_dir_all(&dir);
    st
}
