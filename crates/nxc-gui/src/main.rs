//! Desktop GUI for NexaCompress (Windows & Linux) with Explorer context-menu support.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use nexacompress::{CancelToken, Compressor, Limits, Profile, ResourcePolicy};

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([680.0, 500.0])
            .with_min_inner_size([540.0, 400.0]),
        ..Default::default()
    };
    eframe::run_native(
        "NexaCompress",
        options,
        Box::new(move |cc| {
            apply_theme(&cc.egui_ctx);
            Ok(Box::new(App::from_args(&cc.egui_ctx, &args)))
        }),
    )
}

fn apply_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(15, 23, 42);
    visuals.window_fill = Color32::from_rgb(15, 23, 42);
    visuals.extreme_bg_color = Color32::from_rgb(11, 17, 32);
    visuals.override_text_color = Some(Color32::from_rgb(226, 232, 240));
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 41, 59);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(30, 41, 59);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(51, 65, 85);
    visuals.widgets.active.bg_fill = Color32::from_rgb(2, 132, 199);
    visuals.selection.bg_fill = Color32::from_rgb(2, 132, 199);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    ctx.set_style(style);
}

struct App {
    input_path: String,
    profile: Profile,
    write_index: bool,
    busy: bool,
    output: String,
    rx: Option<Receiver<String>>,
    cancel: Option<CancelToken>,
    progress_bytes: Arc<AtomicU64>,
    total_bytes: u64,
    started_at: Option<Instant>,
    context_menu_installed: bool,
}

impl App {
    fn from_args(ctx: &egui::Context, args: &[String]) -> Self {
        let mut app = Self {
            input_path: String::new(),
            profile: Profile::Balanced,
            write_index: false,
            busy: false,
            output: "Pilih file/folder atau drag-and-drop ke jendela ini.".to_string(),
            rx: None,
            cancel: None,
            progress_bytes: Arc::new(AtomicU64::new(0)),
            total_bytes: 0,
            started_at: None,
            context_menu_installed: is_context_menu_registered(),
        };

        if args.len() >= 2 && args[0] == "--compress" {
            let src = PathBuf::from(&args[1]);
            app.input_path = src.display().to_string();
            let dst = default_compress_dest(&src);
            app.launch_compress(ctx, src, dst);
        } else if args.len() >= 2 && args[0] == "--extract" {
            let src = PathBuf::from(&args[1]);
            app.input_path = src.display().to_string();
            app.launch_auto_extract(ctx, src);
        } else if let Some(first) = args.first() {
            app.input_path = first.clone();
        }
        app
    }

    fn start_task<F>(
        &mut self,
        ctx: &egui::Context,
        cancel: Option<CancelToken>,
        total_bytes: u64,
        f: F,
    ) where
        F: FnOnce(Arc<AtomicU64>) -> String + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let progress = Arc::new(AtomicU64::new(0));
        self.rx = Some(rx);
        self.cancel = cancel;
        self.progress_bytes = Arc::clone(&progress);
        self.total_bytes = total_bytes;
        self.started_at = Some(Instant::now());
        self.busy = true;
        self.output = "Memproses...".to_string();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(f(progress));
            ctx.request_repaint();
        });
    }

    fn launch_compress(&mut self, ctx: &egui::Context, src: PathBuf, dst: PathBuf) {
        let is_dir = src.is_dir();
        let profile = self.profile;
        let write_index = self.write_index;
        let total = if is_dir {
            0
        } else {
            std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0)
        };
        let token = CancelToken::new();
        let t_clone = token.clone();
        self.start_task(ctx, Some(token), total, move |prog| {
            if is_dir {
                run_compress_dir(&src, &dst, profile, write_index, &t_clone, &prog)
            } else {
                run_compress(&src, &dst, profile, write_index, &t_clone, &prog)
            }
        });
    }

    fn launch_auto_extract(&mut self, ctx: &egui::Context, src: PathBuf) {
        let token = CancelToken::new();
        let t_clone = token.clone();
        self.start_task(ctx, Some(token), 0, move |prog| {
            run_auto_extract(&src, &t_clone, &prog)
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(msg) => {
                    self.output = msg;
                    self.busy = false;
                    self.rx = None;
                    self.cancel = None;
                    self.started_at = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.output = "Error: proses terhenti tiba-tiba.".to_string();
                    self.busy = false;
                    self.rx = None;
                    self.cancel = None;
                    self.started_at = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            }
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        if let Some(path) = dropped {
            self.input_path = path.display().to_string();
        }

        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::from_rgb(15, 23, 42))
                    .inner_margin(Margin::same(16)),
            )
            .show(ctx, |ui| {
                // Header
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("NexaCompress")
                            .size(21.0)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.label(
                        RichText::new("v0.9")
                            .size(12.0)
                            .color(Color32::from_rgb(56, 189, 248)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if self.context_menu_installed {
                            "Klik Kanan: Aktif (Hapus)"
                        } else {
                            "Pasang Menu Klik Kanan"
                        };
                        if ui.button(label).clicked() {
                            match toggle_context_menu(self.context_menu_installed) {
                                Ok(new_state) => {
                                    self.context_menu_installed = new_state;
                                    self.output = if new_state {
                                        "Menu klik kanan Windows Explorer berhasil dipasang."
                                            .to_string()
                                    } else {
                                        "Menu klik kanan Windows Explorer berhasil dihapus."
                                            .to_string()
                                    };
                                }
                                Err(err) => self.output = format!("Error: {err}"),
                            }
                        }
                    });
                });

                ui.add_space(6.0);

                // Source card
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Sumber").strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let trimmed = self.input_path.trim();
                            if !trimmed.is_empty() {
                                let p = Path::new(trimmed);
                                let badge = if p.is_dir() {
                                    "Folder".to_string()
                                } else if let Ok(m) = std::fs::metadata(p) {
                                    format!("File • {:.2} MiB", m.len() as f64 / (1024.0 * 1024.0))
                                } else {
                                    "Path belum ditemukan".to_string()
                                };
                                ui.label(
                                    RichText::new(badge)
                                        .size(11.5)
                                        .color(Color32::from_rgb(148, 163, 184)),
                                );
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.input_path)
                                .hint_text("Seret file/folder ke sini atau pilih lewat tombol...")
                                .desired_width(ui.available_width() - 165.0),
                        );
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("File..."))
                            .clicked()
                        {
                            if let Some(path) = rfd::FileDialog::new().pick_file() {
                                self.input_path = path.display().to_string();
                            }
                        }
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Folder..."))
                            .clicked()
                        {
                            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                                self.input_path = path.display().to_string();
                            }
                        }
                    });
                });

                // Options & Actions card
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Profil:").strong());
                        ui.selectable_value(&mut self.profile, Profile::Fast, "Fast");
                        ui.selectable_value(&mut self.profile, Profile::Balanced, "Balanced");
                        ui.selectable_value(&mut self.profile, Profile::Max, "Max");
                        ui.separator();
                        ui.checkbox(&mut self.write_index, "Seekable index");
                    });

                    ui.add_space(4.0);
                    let has_path = !self.input_path.trim().is_empty();
                    let enabled = !self.busy && has_path;

                    ui.horizontal(|ui| {
                        let compress_btn = egui::Button::new(
                            RichText::new("Compress...").strong().color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(2, 132, 199));
                        if ui.add_enabled(enabled, compress_btn).clicked() {
                            let src = PathBuf::from(self.input_path.trim());
                            let base = src.file_name().and_then(|s| s.to_str()).unwrap_or("output");
                            if let Some(dst) = rfd::FileDialog::new()
                                .set_file_name(format!("{base}.nxc"))
                                .save_file()
                            {
                                self.launch_compress(ctx, src, dst);
                            }
                        }

                        if ui
                            .add_enabled(enabled, egui::Button::new("Extract..."))
                            .clicked()
                        {
                            let src = PathBuf::from(self.input_path.trim());
                            let is_tar = Compressor::new(Limits::default())
                                .and_then(|e| e.is_tar_archive(&src))
                                .unwrap_or(false);
                            if is_tar {
                                if let Some(dst_dir) = rfd::FileDialog::new().pick_folder() {
                                    let token = CancelToken::new();
                                    let t_clone = token.clone();
                                    self.start_task(ctx, Some(token), 0, move |prog| {
                                        run_decompress_dir(&src, &dst_dir, &t_clone, &prog)
                                    });
                                }
                            } else {
                                let stem = src
                                    .file_stem()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("restored");
                                if let Some(dst) =
                                    rfd::FileDialog::new().set_file_name(stem).save_file()
                                {
                                    let token = CancelToken::new();
                                    let t_clone = token.clone();
                                    self.start_task(ctx, Some(token), 0, move |prog| {
                                        run_decompress(&src, &dst, &t_clone, &prog)
                                    });
                                }
                            }
                        }

                        ui.separator();

                        if ui.add_enabled(enabled, egui::Button::new("Info")).clicked() {
                            let src = PathBuf::from(self.input_path.trim());
                            self.start_task(ctx, None, 0, move |_| run_info(&src));
                        }
                        if ui.add_enabled(enabled, egui::Button::new("Test")).clicked() {
                            let src = PathBuf::from(self.input_path.trim());
                            self.start_task(ctx, None, 0, move |_| run_test(&src));
                        }
                        if ui
                            .add_enabled(enabled, egui::Button::new("Benchmark"))
                            .clicked()
                        {
                            let src = PathBuf::from(self.input_path.trim());
                            self.start_task(ctx, None, 0, move |_| run_benchmark(&src));
                        }

                        if self.busy {
                            if let Some(token) = &self.cancel {
                                let cancel_btn = egui::Button::new(
                                    RichText::new("Cancel").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(185, 28, 28));
                                if ui.add(cancel_btn).clicked() {
                                    token.cancel();
                                }
                            }
                        }
                    });
                });

                if self.busy {
                    let done = self.progress_bytes.load(Ordering::Relaxed);
                    let secs = self
                        .started_at
                        .map(|t| t.elapsed().as_secs_f32())
                        .unwrap_or(0.0);
                    if self.total_bytes > 0 {
                        let frac = (done as f32 / self.total_bytes as f32).clamp(0.0, 1.0);
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .fill(Color32::from_rgb(14, 165, 233))
                                .text(format!(
                                    "{:.1} / {:.1} MiB ({:.0}%) • {secs:.1}s",
                                    done as f64 / (1024.0 * 1024.0),
                                    self.total_bytes as f64 / (1024.0 * 1024.0),
                                    frac * 100.0
                                )),
                        );
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "Memproses {:.1} MiB • {secs:.1}s...",
                                done as f64 / (1024.0 * 1024.0)
                            ))
                            .color(Color32::from_rgb(56, 189, 248)),
                        );
                    }
                }

                // Output log card
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.output)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY)
                                .desired_rows(11)
                                .interactive(false),
                        );
                    });
                });
            });
    }
}

fn card_frame() -> Frame {
    Frame::new()
        .fill(Color32::from_rgb(20, 30, 48))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(51, 65, 85)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
}

fn default_compress_dest(src: &Path) -> PathBuf {
    let parent = src.parent().unwrap_or_else(|| Path::new("."));
    let base = src.file_name().and_then(|s| s.to_str()).unwrap_or("output");
    parent.join(format!("{base}.nxc"))
}

fn run_auto_extract(src: &Path, cancel: &CancelToken, progress: &AtomicU64) -> String {
    let Ok(engine) = Compressor::new(Limits::for_policy(ResourcePolicy::Normal)) else {
        return "Error: gagal inisialisasi engine".to_string();
    };
    let parent = src.parent().unwrap_or_else(|| Path::new("."));
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("extracted");
    match engine.is_tar_archive(src) {
        Ok(true) => {
            let dst_dir = parent.join(stem);
            run_decompress_dir(src, &dst_dir, cancel, progress)
        }
        Ok(false) => {
            let dst = parent.join(stem);
            run_decompress(src, &dst, cancel, progress)
        }
        Err(e) => format!("Error: {e}"),
    }
}

#[cfg(windows)]
fn is_context_menu_registered() -> bool {
    std::process::Command::new("reg")
        .args(["query", r"HKCU\Software\Classes\*\shell\NexaCompress"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn is_context_menu_registered() -> bool {
    false
}

#[cfg(windows)]
fn toggle_context_menu(currently_installed: bool) -> Result<bool, String> {
    if currently_installed {
        for key in [
            r"HKCU\Software\Classes\*\shell\NexaCompress",
            r"HKCU\Software\Classes\Directory\shell\NexaCompress",
            r"HKCU\Software\Classes\.nxc",
            r"HKCU\Software\Classes\NexaCompress.Archive",
        ] {
            let _ = std::process::Command::new("reg")
                .args(["delete", key, "/f"])
                .output();
        }
        return Ok(false);
    }

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_str = exe.display().to_string();
    let compress_cmd = format!("\"{exe_str}\" --compress \"%1\"");
    let extract_cmd = format!("\"{exe_str}\" --extract \"%1\"");

    reg_add(
        r"HKCU\Software\Classes\*\shell\NexaCompress",
        None,
        "Compress with NexaCompress (.nxc)",
    )?;
    reg_add(
        r"HKCU\Software\Classes\*\shell\NexaCompress",
        Some("Icon"),
        &exe_str,
    )?;
    reg_add(
        r"HKCU\Software\Classes\*\shell\NexaCompress\command",
        None,
        &compress_cmd,
    )?;

    reg_add(
        r"HKCU\Software\Classes\Directory\shell\NexaCompress",
        None,
        "Compress folder with NexaCompress (.nxc)",
    )?;
    reg_add(
        r"HKCU\Software\Classes\Directory\shell\NexaCompress",
        Some("Icon"),
        &exe_str,
    )?;
    reg_add(
        r"HKCU\Software\Classes\Directory\shell\NexaCompress\command",
        None,
        &compress_cmd,
    )?;

    reg_add(r"HKCU\Software\Classes\.nxc", None, "NexaCompress.Archive")?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive",
        None,
        "NexaCompress Archive",
    )?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive\shell\extract",
        None,
        "Extract with NexaCompress",
    )?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive\shell\extract\command",
        None,
        &extract_cmd,
    )?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive\shell\open\command",
        None,
        &extract_cmd,
    )?;

    Ok(true)
}

#[cfg(windows)]
fn reg_add(key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new("reg");
    cmd.args(["add", key]);
    if let Some(n) = name {
        cmd.args(["/v", n]);
    } else {
        cmd.arg("/ve");
    }
    cmd.args(["/t", "REG_SZ", "/d", value, "/f"]);
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(not(windows))]
fn toggle_context_menu(_currently_installed: bool) -> Result<bool, String> {
    Err("Menu klik kanan hanya tersedia di Windows.".to_string())
}

fn run_compress_dir(
    src_dir: &Path,
    dst: &Path,
    profile: Profile,
    write_index: bool,
    cancel: &CancelToken,
    progress: &AtomicU64,
) -> String {
    let t0 = Instant::now();
    let limits = Limits::for_policy(ResourcePolicy::Normal);
    let chunk_size = limits.max_chunk_size.min(1024 * 1024);
    let res = Compressor::with_options(limits, profile, chunk_size, write_index)
        .and_then(|e| e.compress_dir(src_dir, dst, Some(cancel), Some(progress)));
    match res {
        Ok(s) => {
            let pct = if s.total_uncompressed == 0 {
                100.0
            } else {
                (s.total_stream_bytes as f64 / s.total_uncompressed as f64) * 100.0
            };
            format!(
                "Kompresi folder berhasil ({:.2}s)!\nInput : {} bytes\nOutput: {} bytes ({pct:.1}%)\nChunks: {}\nFile  : {}",
                t0.elapsed().as_secs_f64(),
                s.total_uncompressed,
                s.total_stream_bytes,
                s.chunk_count,
                dst.display()
            )
        }
        Err(e) => format!("Error: {e}"),
    }
}

fn run_decompress_dir(
    src: &Path,
    dst_dir: &Path,
    cancel: &CancelToken,
    progress: &AtomicU64,
) -> String {
    let t0 = Instant::now();
    let limits = Limits::for_policy(ResourcePolicy::Normal);
    let res = Compressor::new(limits)
        .and_then(|e| e.decompress_dir(src, dst_dir, Some(cancel), Some(progress)));
    match res {
        Ok(s) => format!(
            "Ekstrak folder berhasil ({:.2}s)!\nInput : {} bytes\nOutput: {} bytes\nChunks: {}\nFolder: {}",
            t0.elapsed().as_secs_f64(),
            s.total_stream_bytes,
            s.total_uncompressed,
            s.chunk_count,
            dst_dir.display()
        ),
        Err(e) => format!("Error: {e}"),
    }
}

fn run_compress(
    src: &Path,
    dst: &Path,
    profile: Profile,
    write_index: bool,
    cancel: &CancelToken,
    progress: &AtomicU64,
) -> String {
    let t0 = Instant::now();
    let limits = Limits::for_policy(ResourcePolicy::Normal);
    let chunk_size = limits.max_chunk_size.min(1024 * 1024);
    let res = Compressor::with_options(limits, profile, chunk_size, write_index).and_then(|e| {
        let src_file = std::fs::File::open(src)?;
        let orig = src_file.metadata().ok().map(|m| m.len());
        let tmp = dst.with_extension("nxc.tmp");
        let out_file = std::fs::File::create(&tmp)?;
        let r = e.compress_reader_with_progress(
            std::io::BufReader::new(src_file),
            std::io::BufWriter::new(out_file),
            orig,
            Some(cancel),
            Some(progress),
        );
        match r {
            Ok(s) => {
                std::fs::rename(&tmp, dst)?;
                Ok(s)
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp);
                Err(err)
            }
        }
    });
    match res {
        Ok(s) => {
            let pct = if s.total_uncompressed == 0 {
                100.0
            } else {
                (s.total_stream_bytes as f64 / s.total_uncompressed as f64) * 100.0
            };
            format!(
                "Kompresi berhasil ({:.2}s)!\nInput : {} bytes\nOutput: {} bytes ({pct:.1}%)\nChunks: {}\nFile  : {}",
                t0.elapsed().as_secs_f64(),
                s.total_uncompressed,
                s.total_stream_bytes,
                s.chunk_count,
                dst.display()
            )
        }
        Err(e) => format!("Error: {e}"),
    }
}

fn run_decompress(src: &Path, dst: &Path, cancel: &CancelToken, progress: &AtomicU64) -> String {
    let t0 = Instant::now();
    let limits = Limits::for_policy(ResourcePolicy::Normal);
    let res = Compressor::new(limits).and_then(|e| {
        let src_file = std::fs::File::open(src)?;
        let tmp = dst.with_extension("tmp");
        let out_file = std::fs::File::create(&tmp)?;
        let r = e.decompress_reader_with_progress(
            std::io::BufReader::new(src_file),
            std::io::BufWriter::new(out_file),
            Some(cancel),
            Some(progress),
        );
        match r {
            Ok(s) => {
                std::fs::rename(&tmp, dst)?;
                Ok(s)
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp);
                Err(err)
            }
        }
    });
    match res {
        Ok(s) => format!(
            "Dekompresi berhasil ({:.2}s)!\nInput : {} bytes\nOutput: {} bytes\nChunks: {}\nFile  : {}",
            t0.elapsed().as_secs_f64(),
            s.total_stream_bytes,
            s.total_uncompressed,
            s.chunk_count,
            dst.display()
        ),
        Err(e) => format!("Error: {e}"),
    }
}

fn run_info(src: &Path) -> String {
    let res = Compressor::new(Limits::for_policy(ResourcePolicy::Normal))
        .and_then(|e| e.inspect_file(src));
    match res {
        Ok(i) => format!(
            "Format        : {}.{}\nChunks        : {}\nUncompressed  : {} bytes\nPayload       : {} bytes\nMax chunk size: {} bytes\nBLAKE3 digest : {}\nSeekable index: {}",
            i.header.format_major,
            i.header.format_minor,
            i.chunk_count,
            i.total_uncompressed,
            i.total_payload_bytes,
            i.header.max_chunk_size,
            i.has_digest,
            i.has_index,
        ),
        Err(e) => format!("Error: {e}"),
    }
}

fn run_test(src: &Path) -> String {
    let res =
        Compressor::new(Limits::for_policy(ResourcePolicy::Normal)).and_then(|e| e.test_file(src));
    match res {
        Ok(s) => format!(
            "Integritas OK!\nChunks      : {}\nUncompressed: {} bytes",
            s.chunk_count, s.total_uncompressed
        ),
        Err(e) => format!("GAGAL: {e}"),
    }
}

fn run_benchmark(src: &Path) -> String {
    let data = match std::fs::read(src) {
        Ok(d) => d,
        Err(e) => return format!("Error: {e}"),
    };
    match nxc_bench::benchmark_bytes(&data, 3) {
        Ok(r) => {
            let mut out = format!(
                "Input : {} bytes\nBLAKE3: {}\nReps  : {}\n\n",
                r.input_bytes, r.input_blake3, r.repetitions
            );
            for row in r.rows {
                let pct = if r.input_bytes == 0 {
                    100.0
                } else {
                    (row.compressed_bytes as f64 / r.input_bytes as f64) * 100.0
                };
                out.push_str(&format!(
                    "{:<8?} {:>10} bytes ({:>5.1}%)  enc {:>6.2} MiB/s  dec {:>6.2} MiB/s\n",
                    row.profile,
                    row.compressed_bytes,
                    pct,
                    nxc_bench::mib_per_sec(r.input_bytes, row.encode_time),
                    nxc_bench::mib_per_sec(r.input_bytes, row.decode_time),
                ));
            }
            out
        }
        Err(e) => format!("Error: {e}"),
    }
}
