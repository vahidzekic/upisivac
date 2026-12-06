//! Komandna linija:
//!   upisivac lista
//!   upisivac upisi <slika> <disk> [--fajl F] [--bez-provere] [--veliki] [--da]
//! (i engleski: list, write, --file, --no-verify, --allow-large, --yes, --en)

use crate::disks;
use crate::i18n::{english, set_english, tr, trf};
use crate::status::{Phase, StdoutSink};
use crate::util::size;
use crate::write::{flash_here, Job};
use std::io::{BufRead, Write};
use std::path::PathBuf;

fn help() {
    if english() {
        println!(
            "Upisivač {v} – writes .img/.iso (also .xz, .gz, .zip) to a USB drive\n\n\
             Without arguments it opens the window. Command line:\n  \
             upisivac list\n  \
             upisivac write <image> <disk> [--file F] [--no-verify] [--allow-large] [--yes]\n\n\
             <disk> is the id from `list` (macOS: disk4, Windows: 2).\n\
             --file F       after writing, copy F to the first FAT partition (e.g. rig.txt)\n\
             On macOS `write` asks for your password (or run it with sudo).",
            v = env!("CARGO_PKG_VERSION")
        );
    } else {
        println!(
            "Upisivač {v} – upisuje .img/.iso (i .xz, .gz, .zip) na USB fleš\n\n\
             Bez argumenata otvara prozor. Komandna linija:\n  \
             upisivac lista\n  \
             upisivac upisi <slika> <disk> [--fajl F] [--bez-provere] [--veliki] [--da]\n\n\
             <disk> je oznaka iz `lista` (macOS: disk4, Windows: 2).\n\
             --fajl F       posle upisa kopiraj F na prvu FAT particiju (npr. rig.txt)\n\
             Na macOS-u `upisi` traži tvoju lozinku (ili ga pokreni sa sudo).",
            v = env!("CARGO_PKG_VERSION")
        );
    }
}

pub fn main(args: &[String]) -> i32 {
    let mut args: Vec<String> = args.to_vec();
    if let Some(i) = args.iter().position(|a| a == "--en") {
        set_english(true);
        args.remove(i);
    }
    if let Some(i) = args.iter().position(|a| a == "--sr") {
        set_english(false);
        args.remove(i);
    }
    match args.first().map(String::as_str) {
        Some("lista") | Some("list") => list(),
        Some("upisi") | Some("upiši") | Some("write") => write(&args[1..]),
        Some("--version") | Some("-V") => {
            println!("upisivac {}", env!("CARGO_PKG_VERSION"));
            0
        }
        _ => {
            help();
            if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "pomoc" | "pomoć") { 0 } else { 2 }
        }
    }
}

fn list() -> i32 {
    match disks::list() {
        Ok(v) if v.is_empty() => {
            println!("{}", tr!("Nema USB diskova.", "No USB drives found."));
            0
        }
        Ok(v) => {
            for d in v {
                let note = match (&d.blocked, d.large()) {
                    (Some(r), _) => format!("  [{}: {}]", tr!("zabranjeno", "blocked"), r),
                    (None, true) => format!("  [{}]", tr!("veći od 256 GB – treba --veliki", "larger than 256 GB – needs --allow-large")),
                    _ => String::new(),
                };
                println!("{:<8} {:>9}  {}  ({}){}", d.id, size(d.size), d.name, d.bus, note);
                if !d.volumes.is_empty() {
                    println!("{:<8} {:>9}  {}", "", "", d.volumes.join(", "));
                }
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn write(a: &[String]) -> i32 {
    let mut pos = Vec::new();
    let mut extra = None;
    let mut verify = true;
    let mut large = false;
    let mut yes = false;
    let mut i = 0;
    while i < a.len() {
        match a[i].as_str() {
            "--fajl" | "--file" => {
                i += 1;
                extra = a.get(i).map(PathBuf::from);
            }
            "--bez-provere" | "--no-verify" => verify = false,
            "--veliki" | "--allow-large" => large = true,
            "--da" | "--yes" | "-y" => yes = true,
            x => pos.push(x.to_string()),
        }
        i += 1;
    }
    if pos.len() != 2 {
        help();
        return 2;
    }
    let img = PathBuf::from(&pos[0]);
    let info = match crate::image::inspect(&img) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let d = match disks::checked(&pos[1], large) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    if let Some(w) = info.warning() {
        eprintln!("! {w}");
    }
    if let Some(x) = &extra {
        if !x.is_file() {
            eprintln!("{}", trf!("Nema fajla {}", "No such file {}", x.display()));
            return 1;
        }
    }
    if !yes {
        print!(
            "{}",
            trf!(
                "Svi podaci na „{}“ ({}) biće obrisani. Upisati {}? [da/ne] ",
                "All data on “{}” ({}) will be erased. Write {}? [yes/no] ",
                d.name,
                size(d.size),
                info.name
            )
        );
        let _ = std::io::stdout().flush();
        let mut l = String::new();
        let _ = std::io::stdin().lock().read_line(&mut l);
        if !matches!(l.trim().to_lowercase().as_str(), "da" | "d" | "yes" | "y") {
            println!("{}", tr!("Odustao.", "Aborted."));
            return 1;
        }
    }
    let job = Job { image: img, disk: d.id.clone(), extra, verify, allow_large: large };
    let st = flash_here(&job, &StdoutSink::new());
    println!();
    match st.phase {
        Phase::Done => {
            println!(
                "{}",
                trf!(
                    "Gotovo: upisano {} za {:.0} s{}.",
                    "Done: wrote {} in {:.0} s{}.",
                    size(st.bytes),
                    st.write_secs,
                    if st.verified { tr!(", provera OK", ", verified") } else { "" }
                )
            );
            if let Some(c) = st.copied {
                println!("{}", trf!("Kopirano: {}", "Copied: {}", c));
            }
            if st.ejected {
                println!("{}", tr!("Fleš je izbačen – možeš da ga izvadiš.", "The drive was ejected – you can remove it."));
            }
            0
        }
        _ => {
            eprintln!("{}: {}", st.phase.label(), st.msg);
            1
        }
    }
}
