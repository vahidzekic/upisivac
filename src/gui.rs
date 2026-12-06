//! Prozor (egui).

use crate::disks::{self, Disk};
use crate::i18n::{english, set_english, tr, trf};
use crate::image::{self, ImageInfo};
use crate::status::{MemSink, Phase, Status};
use crate::util::size;
use crate::write::Job;
use eframe::egui::{self, Align, Color32, Layout, RichText};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ICON: &[u8] = include_bytes!("../assets/icon-256.png");
const ACCENT: Color32 = Color32::from_rgb(0x1f, 0x8a, 0x70);

struct Shared {
    disks: Mutex<Vec<Disk>>,
    disks_err: Mutex<Option<String>>,
    status: Arc<Mutex<Status>>,
    busy: AtomicBool,
    cancel: Arc<AtomicBool>,
    refresh: AtomicBool,
}

pub struct App {
    sh: Arc<Shared>,
    image: Option<ImageInfo>,
    image_err: Option<String>,
    sel: Option<String>,
    extra: Option<PathBuf>,
    verify: bool,
    show_large: bool,
    confirm: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let sh = Arc::new(Shared {
            disks: Mutex::new(Vec::new()),
            disks_err: Mutex::new(None),
            status: Arc::new(Mutex::new(Status::default())),
            busy: AtomicBool::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
            refresh: AtomicBool::new(true),
        });
        let s2 = sh.clone();
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            let mut since = 0u32;
            loop {
                if !s2.busy.load(Ordering::Relaxed) && (s2.refresh.swap(false, Ordering::Relaxed) || since >= 15) {
                    since = 0;
                    match disks::list() {
                        Ok(v) => {
                            let mut d = s2.disks.lock().unwrap();
                            if *d != v {
                                *d = v;
                                ctx.request_repaint();
                            }
                            if s2.disks_err.lock().unwrap().take().is_some() {
                                ctx.request_repaint();
                            }
                        }
                        Err(e) => {
                            *s2.disks_err.lock().unwrap() = Some(e);
                            ctx.request_repaint();
                        }
                    }
                }
                since += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        cc.egui_ctx.set_visuals(egui::Visuals { selection: egui::style::Selection { bg_fill: ACCENT, ..Default::default() }, ..cc.egui_ctx.global_style().visuals.clone() });
        App { sh, image: None, image_err: None, sel: None, extra: None, verify: true, show_large: false, confirm: false }
    }

    fn set_image(&mut self, p: PathBuf) {
        match image::inspect(&p) {
            Ok(i) => {
                self.image = Some(i);
                self.image_err = None;
            }
            Err(e) => {
                self.image = None;
                self.image_err = Some(e);
            }
        }
        *self.sh.status.lock().unwrap() = Status::default();
    }

    fn busy(&self) -> bool {
        self.sh.busy.load(Ordering::Relaxed)
    }

    fn disk_ok(&self, d: &Disk) -> Result<(), String> {
        if let Some(r) = &d.blocked {
            return Err(r.clone());
        }
        if let Some(sz) = self.image.as_ref().and_then(|i| i.size) {
            if sz > d.size {
                return Err(trf!("premali za ovu sliku ({})", "too small for this image ({})", size(sz)));
            }
        }
        Ok(())
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (Some(img), Some(disk)) = (self.image.clone(), self.sel.clone()) else { return };
        let job = Job { image: img.path, disk, extra: self.extra.clone(), verify: self.verify, allow_large: self.show_large };
        self.sh.busy.store(true, Ordering::Relaxed);
        self.sh.cancel.store(false, Ordering::Relaxed);
        *self.sh.status.lock().unwrap() = Status { phase: Phase::Prepare, ..Default::default() };
        let sh = self.sh.clone();
        let c2 = ctx.clone();
        std::thread::spawn(move || {
            let c3 = c2.clone();
            let sink = MemSink {
                st: sh.status.clone(),
                cancel: sh.cancel.clone(),
                repaint: Some(Box::new(move || c3.request_repaint())),
            };
            #[cfg(target_os = "macos")]
            crate::mac::run_elevated(&job, &sink);
            #[cfg(not(target_os = "macos"))]
            crate::write::flash_here(&job, &sink);
            sh.busy.store(false, Ordering::Relaxed);
            sh.refresh.store(true, Ordering::Relaxed);
            c2.request_repaint();
        });
    }

    fn section(ui: &mut egui::Ui, n: &str, title: &str) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(n).strong().color(ACCENT).size(16.0));
            ui.label(RichText::new(title).strong().size(16.0));
        });
        ui.add_space(4.0);
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let busy = self.busy();
        if !busy {
            if let Some(p) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty())) {
                self.set_image(p);
            }
        }

        ui.horizontal(|ui| {
            ui.label(RichText::new("Upisivač").size(24.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.selectable_label(english(), "EN").clicked() {
                    set_english(true);
                }
                if ui.selectable_label(!english(), "SR").clicked() {
                    set_english(false);
                }
            });
        });
        ui.label(RichText::new(tr!(
            "Upisuje .img i .iso slike (i .xz, .gz, .zip) na USB fleš.",
            "Writes .img and .iso images (also .xz, .gz, .zip) to a USB drive."
        )).weak());

        // 1. slika
        Self::section(ui, "1", tr!("Slika", "Image"));
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                if ui.button(tr!("Izaberi sliku…", "Choose image…")).clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter(tr!("Slike diska", "Disk images"), &["img", "iso", "xz", "gz", "zip", "raw", "bin"])
                        .add_filter(tr!("Svi fajlovi", "All files"), &["*"])
                        .pick_file()
                    {
                        self.set_image(p);
                    }
                }
                match &self.image {
                    Some(i) => {
                        ui.label(RichText::new(&i.name).strong());
                    }
                    None => {
                        ui.label(RichText::new(tr!("ili je prevuci u prozor", "or drop it into the window")).weak());
                    }
                }
            });
        });
        if let Some(i) = &self.image {
            let mut d = format!("{} {}", tr!("fajl", "file"), size(i.file_size));
            if let Some(n) = &i.inner {
                d.push_str(&format!("  ·  zip: {n}"));
            }
            match i.size {
                Some(s) if i.kind != image::Kind::Raw => d.push_str(&format!("  ·  {} {}", tr!("raspakovano", "unpacked"), size(s))),
                None => d.push_str(&format!("  ·  {}", tr!("spakovano – raspakuje se u toku upisa", "compressed – unpacked while writing"))),
                _ => {}
            }
            if i.iso {
                d.push_str("  ·  ISO");
            }
            ui.label(RichText::new(d).weak());
            if let Some(w) = i.warning() {
                ui.colored_label(ui.visuals().warn_fg_color, w);
            }
        }
        if let Some(e) = &self.image_err {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }

        // 2. disk
        Self::section(ui, "2", tr!("USB fleš", "USB drive"));
        let disks = self.sh.disks.lock().unwrap().clone();
        if let Some(e) = self.sh.disks_err.lock().unwrap().clone() {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        let shown: Vec<&Disk> = disks.iter().filter(|d| self.show_large || !d.large()).collect();
        if self.sel.as_ref().is_some_and(|s| !shown.iter().any(|d| &d.id == s && self.disk_ok(d).is_ok())) && !busy {
            self.sel = None;
        }
        ui.add_enabled_ui(!busy, |ui| {
            if shown.is_empty() {
                ui.label(RichText::new(tr!("Ubaci USB fleš…", "Insert a USB drive…")).weak());
            }
            for d in &shown {
                let ok = self.disk_ok(d);
                let selected = self.sel.as_deref() == Some(d.id.as_str());
                let mut text = RichText::new(d.label());
                if ok.is_err() {
                    text = text.weak();
                }
                let r = ui.add_enabled(ok.is_ok(), egui::Button::selectable(selected, text));
                if r.clicked() {
                    self.sel = Some(d.id.clone());
                }
                if let Err(why) = ok {
                    ui.label(RichText::new(format!("    {why}")).small().weak());
                } else if d.large() {
                    ui.label(RichText::new(tr!("    veći od 256 GB – proveri da to nije tvoj disk sa podacima", "    larger than 256 GB – make sure it is not your data disk")).small().color(ui.visuals().warn_fg_color));
                }
            }
            let hidden = disks.iter().filter(|d| d.large()).count();
            if hidden > 0 || self.show_large {
                ui.checkbox(&mut self.show_large, trf!("Prikaži i velike diskove (preko 256 GB): {}", "Show large disks (over 256 GB): {}", hidden));
            }
        });

        // 3. opcije
        Self::section(ui, "3", tr!("Opcije", "Options"));
        ui.add_enabled_ui(!busy, |ui| {
            ui.checkbox(&mut self.verify, tr!("Proveri upisano posle upisa", "Verify after writing"));
            ui.horizontal(|ui| {
                if ui.button(tr!("Dodaj fajl na fleš…", "Add a file to the drive…")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        self.extra = Some(p);
                    }
                }
                match &self.extra {
                    Some(x) => {
                        ui.label(x.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
                        if ui.small_button("✕").clicked() {
                            self.extra = None;
                        }
                    }
                    None => {
                        ui.label(RichText::new(tr!("(opciono)", "(optional)")).weak());
                    }
                }
            });
            ui.label(RichText::new(tr!(
                "Kopira se na prvu FAT particiju posle upisa, npr. rig.txt za Rudar OS.",
                "Copied to the first FAT partition after writing, e.g. rig.txt for Rudar OS."
            )).small().weak());
        });

        // 4. upis
        ui.add_space(14.0);
        let ready = self.image.is_some() && self.sel.is_some() && !busy;
        ui.horizontal(|ui| {
            let b = egui::Button::new(RichText::new(tr!("Upiši", "Write")).size(17.0).strong().color(Color32::WHITE))
                .fill(if ready { ACCENT } else { ui.visuals().widgets.inactive.bg_fill })
                .min_size(egui::vec2(140.0, 36.0));
            if ui.add_enabled(ready, b).clicked() {
                self.confirm = true;
            }
            if busy {
                let st = self.sh.status.lock().unwrap().phase;
                if matches!(st, Phase::Write | Phase::Verify) && ui.button(tr!("Prekini", "Cancel")).clicked() {
                    self.sh.cancel.store(true, Ordering::Relaxed);
                }
            }
        });

        let st = self.sh.status.lock().unwrap().clone();
        if st.phase != Phase::Idle {
            ui.add_space(8.0);
            match st.phase {
                Phase::Write | Phase::Verify => {
                    let mut t = format!("{}  {:.0}%", st.phase.label(), st.fraction() * 100.0);
                    if st.speed_mb() > 0.0 {
                        t.push_str(&format!("  ·  {}  ·  {:.0} MB/s", size(st.bytes), st.speed_mb()));
                    }
                    ui.add(egui::ProgressBar::new(st.fraction()).fill(ACCENT).text(t));
                }
                Phase::Done => {
                    let mut t = trf!("Gotovo! Upisano {}", "Done! Wrote {}", size(st.bytes));
                    if st.verified {
                        t.push_str(tr!(", provera je prošla", ", verified"));
                    }
                    t.push('.');
                    ui.label(RichText::new(t).strong().color(ACCENT));
                    if let Some(c) = &st.copied {
                        ui.label(trf!("Kopiran fajl: {}", "Copied file: {}", c));
                    }
                    ui.label(if st.ejected {
                        tr!("Fleš je izbačen – možeš da ga izvadiš.", "The drive was ejected – you can remove it.")
                    } else {
                        tr!("Možeš da izvadiš fleš.", "You can remove the drive.")
                    });
                }
                Phase::Failed | Phase::Cancelled => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("{}: {}", st.phase.label(), st.msg));
                }
                p => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(p.label());
                    });
                }
            }
        }

        if busy {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        if self.confirm {
            let d = disks.iter().find(|d| Some(&d.id) == self.sel.as_ref()).cloned();
            let mut open = true;
            egui::Window::new(tr!("Potvrda", "Confirm"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(&ctx, |ui| {
                    if let (Some(d), Some(i)) = (&d, &self.image) {
                        ui.label(RichText::new(trf!(
                            "Svi podaci na „{}“ ({}) biće trajno obrisani.",
                            "All data on “{}” ({}) will be permanently erased.",
                            d.name,
                            size(d.size)
                        )).strong());
                        if !d.volumes.is_empty() {
                            ui.label(trf!("Particije: {}", "Partitions: {}", d.volumes.join(", ")));
                        }
                        ui.label(trf!("Upisaću: {}", "Writing: {}", i.name));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let b = egui::Button::new(RichText::new(tr!("Obriši i upiši", "Erase and write")).color(Color32::WHITE)).fill(Color32::from_rgb(0xc0, 0x39, 0x2b));
                            if ui.add(b).clicked() {
                                self.confirm = false;
                                self.start(&ctx);
                            }
                            if ui.button(tr!("Odustani", "Cancel")).clicked() {
                                self.confirm = false;
                            }
                        });
                    } else {
                        self.confirm = false;
                    }
                });
            if !open {
                self.confirm = false;
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Frame::central_panel(ui.style()).inner_margin(18.0).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.body(ui));
        });
    }
}

fn options(renderer: eframe::Renderer) -> eframe::NativeOptions {
    let mut vp = egui::ViewportBuilder::default()
        .with_title("Upisivač")
        .with_inner_size([600.0, 640.0])
        .with_min_inner_size([460.0, 480.0])
        .with_drag_and_drop(true);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) {
        vp = vp.with_icon(icon);
    }
    eframe::NativeOptions { viewport: vp, renderer, ..Default::default() }
}

pub fn run(start: Option<PathBuf>) -> i32 {
    // Glow (OpenGL) je lakši na macOS-u, a wgpu (DirectX 12) na Windowsu; ako prvi ne krene, probaj drugi.
    let order = if cfg!(windows) {
        [eframe::Renderer::Wgpu, eframe::Renderer::Glow]
    } else {
        [eframe::Renderer::Glow, eframe::Renderer::Wgpu]
    };
    let mut last = String::new();
    for r in order {
        match eframe::run_native("Upisivač", options(r), Box::new(|cc| {
            let mut app = App::new(cc);
            if let Some(p) = start.clone() {
                app.set_image(p);
            }
            Ok(Box::new(app))
        })) {
            Ok(()) => return 0,
            Err(e) => last = e.to_string(),
        }
    }
    eprintln!("Upisivač: {last}");
    #[cfg(windows)]
    {
        let _ = rfd::MessageDialog::new()
            .set_title("Upisivač")
            .set_description(format!("{}\n\n{last}", tr!("Prozor ne može da se otvori.", "The window can't be opened.")))
            .show();
    }
    1
}
