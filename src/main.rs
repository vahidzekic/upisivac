#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Upisivač – upisuje .img/.iso slike (i .xz/.gz/.zip) na USB fleš. macOS i Windows.

mod cli;
mod disks;
mod gui;
mod i18n;
mod image;
#[cfg(target_os = "macos")]
mod mac;
mod status;
mod util;
#[cfg(windows)]
mod win;
mod write;

fn main() {
    i18n::detect();
    let args: Vec<String> = std::env::args().collect();
    #[cfg(target_os = "macos")]
    if args.get(1).map(String::as_str) == Some("--helper") {
        std::process::exit(mac::helper_main(&args[2..]));
    }
    // macOS pri pokretanju iz Findera nekad doda -psn_… argument
    let rest: Vec<String> = args.iter().skip(1).filter(|a| !a.starts_with("-psn_")).cloned().collect();
    // jedna putanja do fajla: otvori prozor sa tom slikom
    if rest.len() == 1 && std::path::Path::new(&rest[0]).is_file() {
        std::process::exit(gui::run(Some(rest[0].clone().into())));
    }
    if !rest.is_empty() {
        #[cfg(windows)]
        win::attach_console();
        std::process::exit(cli::main(&rest));
    }
    std::process::exit(gui::run(None));
}
