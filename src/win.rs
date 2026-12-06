//! Windows: PowerShell (Get-Disk) za spisak diskova, upis na \\.\PhysicalDriveN.
//! Program uvek radi kao administrator (manifest requireAdministrator).
//! Pre upisa se sve particije fleša zaključaju i odmontiraju (kao Rufus).

use crate::disks::{self, Disk};
use crate::i18n::{tr, trf};
use crate::status::{Phase, Sink, Status};
use crate::write::{self, Job};
use serde::Deserialize;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::Duration;
use windows_sys::Win32::System::IO::DeviceIoControl;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
const FSCTL_UNLOCK_VOLUME: u32 = 0x0009_001C;
const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
const IOCTL_DISK_UPDATE_PROPERTIES: u32 = 0x0007_0140;
const SHARE_RW: u32 = 0x1 | 0x2;

/// Kada je program pokrenut iz terminala, ispis ide u taj terminal.
pub fn attach_console() {
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}

fn ps(script: &str) -> Result<String, String> {
    let full = format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8; $ProgressPreference='SilentlyContinue'; {script}");
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &full])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("PowerShell: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("PowerShell: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

#[derive(Deserialize)]
struct WinDisk {
    n: u32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    size: Option<i64>,
    #[serde(default)]
    bus: Option<String>,
    #[serde(default)]
    boot: bool,
    #[serde(default)]
    sys: bool,
    #[serde(default)]
    vols: serde_json::Value,
}

const LIST: &str = r#"$ErrorActionPreference='SilentlyContinue'
$r = @(Get-Disk | ForEach-Object {
  $d = $_
  $v = @(Get-Partition -DiskNumber $d.Number | Get-Volume | ForEach-Object {
    $l = $_.FileSystemLabel
    if ($_.DriveLetter) { ("" + $_.DriveLetter + ": " + $l).Trim() } elseif ($l) { $l }
  })
  [pscustomobject]@{ n=[int]$d.Number; name=[string]$d.FriendlyName; size=[int64]$d.Size; bus=[string]$d.BusType; boot=[bool]$d.IsBoot; sys=[bool]$d.IsSystem; vols=$v }
})
ConvertTo-Json -InputObject $r -Compress -Depth 4"#;

pub fn list() -> Result<Vec<Disk>, String> {
    let out = ps(LIST)?;
    let out = out.trim();
    if out.is_empty() {
        return Ok(vec![]);
    }
    let raw: Vec<WinDisk> = serde_json::from_str(out).map_err(|e| format!("Get-Disk JSON: {e}"))?;
    let test = disks::test_mode();
    let mut v = Vec::new();
    for d in raw {
        let bus = d.bus.unwrap_or_default();
        let usb = matches!(bus.as_str(), "USB" | "SD" | "MMC");
        let virt = bus == "File Backed Virtual";
        if !(usb || (test && virt)) {
            continue;
        }
        let volumes = match d.vols {
            serde_json::Value::Array(a) => a.into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            serde_json::Value::String(s) => vec![s],
            _ => vec![],
        };
        let blocked = if d.boot || d.sys {
            Some(tr!("na njemu je pokrenut sistem", "the system is running from it").to_string())
        } else {
            None
        };
        v.push(Disk {
            id: d.n.to_string(),
            name: d.name.unwrap_or_else(|| format!("Disk {}", d.n)).trim().to_string(),
            size: d.size.unwrap_or(0).max(0) as u64,
            bus,
            volumes,
            blocked,
        });
    }
    Ok(v)
}

fn ioctl(f: &File, code: u32) -> bool {
    let mut ret = 0u32;
    unsafe {
        DeviceIoControl(
            f.as_raw_handle() as _,
            code,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut ret,
            std::ptr::null_mut(),
        ) != 0
    }
}

fn open_rw(path: &str) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).share_mode(SHARE_RW).open(path)
}

/// Zaključaj i odmontiraj sve particije diska; ručke ostaju otvorene do kraja upisa.
fn lock_volumes(n: u32) -> Result<Vec<File>, String> {
    let out = ps(&format!(
        "$ErrorActionPreference='SilentlyContinue'; (Get-Partition -DiskNumber {n}).AccessPaths | Where-Object {{ $_ -like '\\\\?\\Volume*' }}"
    ))
    .unwrap_or_default();
    let mut held = Vec::new();
    for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let dev = line.trim_end_matches('\\').replacen(r"\\?\", r"\\.\", 1);
        let Ok(f) = open_rw(&dev) else { continue };
        let mut locked = false;
        for _ in 0..10 {
            if ioctl(&f, FSCTL_LOCK_VOLUME) {
                locked = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        // i bez zaključavanja odmontiraj (forsirano), ali javi ako ni to ne uspe
        if !ioctl(&f, FSCTL_DISMOUNT_VOLUME) && !locked {
            return Err(tr!(
                "Ne mogu da odmontiram particiju na flešu. Zatvori prozore i programe koji ga koriste pa probaj ponovo.",
                "Can't unmount a partition on the drive. Close windows and programs that use it and try again."
            )
            .into());
        }
        held.push(f);
    }
    Ok(held)
}

/// Upis (proces je administrator).
pub fn flash(job: &Job, sink: &dyn Sink, st: &mut Status) -> Result<(), String> {
    let n: u32 = job.disk.parse().map_err(|_| trf!("Neispravan disk: {}", "Invalid disk: {}", job.disk))?;
    let d = disks::checked(&job.disk, job.allow_large)?;
    let held = lock_volumes(n)?;
    let mut dev = open_rw(&format!(r"\\.\PhysicalDrive{n}"))
        .map_err(|e| trf!("Ne mogu da otvorim disk: {}", "Can't open the disk: {}", e))?;
    let r = write::write_image(&job.image, &mut dev, d.size, job.verify, sink, st);
    ioctl(&dev, IOCTL_DISK_UPDATE_PROPERTIES);
    drop(dev);
    for f in &held {
        ioctl(f, FSCTL_UNLOCK_VOLUME);
    }
    drop(held);
    r?;

    st.phase = Phase::Finish;
    sink.set(st);
    let _ = ps(&format!("Update-Disk -Number {n}"));
    if let Some(x) = &job.extra {
        let find = format!(
            r#"$ErrorActionPreference='SilentlyContinue'
$p = Get-Partition -DiskNumber {n} | Where-Object {{ $v = $_ | Get-Volume; $v -and ($v.FileSystemType -match 'FAT') }} | Select-Object -First 1
if (-not $p) {{ exit 0 }}
if (-not $p.DriveLetter -or $p.DriveLetter -eq [char]0) {{
  $p | Add-PartitionAccessPath -AssignDriveLetter | Out-Null
  $p = Get-Partition -DiskNumber {n} -PartitionNumber $p.PartitionNumber
}}
if ($p.DriveLetter -and $p.DriveLetter -ne [char]0) {{ "" + $p.DriveLetter }}"#
        );
        let mut letter = None;
        for _ in 0..15 {
            if let Ok(o) = ps(&find) {
                let o = o.trim();
                if o.len() == 1 && o.chars().all(|c| c.is_ascii_alphabetic()) {
                    letter = Some(o.to_string());
                    break;
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let letter = letter.ok_or_else(|| {
            tr!(
                "Slika je upisana, ali na flešu nema FAT particije na koju bih kopirao dodatni fajl.",
                "The image was written, but there is no FAT partition on the drive to copy the extra file to."
            )
            .to_string()
        })?;
        let name = x.file_name().ok_or("?")?;
        let dest = std::path::PathBuf::from(format!("{letter}:\\")).join(name);
        std::fs::copy(x, &dest).map_err(|e| trf!("Ne mogu da kopiram {}: {}", "Can't copy {}: {}", x.display(), e))?;
        st.copied = Some(dest.display().to_string());
    }
    Ok(())
}
