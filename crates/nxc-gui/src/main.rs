//! Desktop GUI for NexaCompress (Windows & Linux) with Explorer context-menu support.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use nexacompress::{ArchiveEntry, CancelToken, Compressor, Limits, Profile, ResourcePolicy};

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if run_background_action(&args) {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([660.0, 480.0])
            .with_min_inner_size([520.0, 380.0])
            .with_icon(egui::IconData {
                rgba: include_bytes!("icon_48x48.rgba").to_vec(),
                width: 48,
                height: 48,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "NexaCompress",
        options,
        Box::new(move |cc| {
            let dark = matches!(cc.egui_ctx.theme(), egui::Theme::Dark);
            apply_theme(&cc.egui_ctx, dark);
            Ok(Box::new(App::from_args(&cc.egui_ctx, &args, dark)))
        }),
    )
}

/// Runs right-click compress/extract silently without opening a GUI or console window.
fn run_background_action(args: &[String]) -> bool {
    let cli_args: Vec<&str> = match args {
        [flag, path, profile] if flag == "--bg-compress" => {
            vec!["compress", path, "--profile", profile, "--policy", "normal"]
        }
        [flag, path] if flag == "--bg-extract" => {
            vec!["decompress", path, "--auto"]
        }
        _ => return false,
    };

    let cli_name = if cfg!(windows) { "nxc.exe" } else { "nxc" };
    let cli_path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(cli_name)))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(cli_name));

    let mut cmd = std::process::Command::new(&cli_path);
    cmd.args(&cli_args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    match cmd.output() {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let msg = if err.is_empty() {
                format!("Command exited with status {}", out.status)
            } else {
                err
            };
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("NexaCompress")
                .set_description(&msg)
                .show();
        }
        Err(e) => {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("NexaCompress")
                .set_description(format!("Failed to run {}: {e}", cli_path.display()))
                .show();
        }
    }
    true
}

#[derive(Clone, Copy)]
struct Palette {
    bg: Color32,
    surface: Color32,
    border: Color32,
    text: Color32,
    muted: Color32,
    accent: Color32,
    danger: Color32,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: Color32::from_rgb(24, 24, 27),
            surface: Color32::from_rgb(39, 39, 42),
            border: Color32::from_rgb(63, 63, 70),
            text: Color32::from_rgb(244, 244, 245),
            muted: Color32::from_rgb(161, 161, 170),
            accent: Color32::from_rgb(15, 108, 189),
            danger: Color32::from_rgb(185, 28, 28),
        }
    } else {
        Palette {
            bg: Color32::from_rgb(244, 244, 245),
            surface: Color32::WHITE,
            border: Color32::from_rgb(212, 212, 216),
            text: Color32::from_rgb(24, 24, 27),
            muted: Color32::from_rgb(82, 82, 91),
            accent: Color32::from_rgb(15, 108, 189),
            danger: Color32::from_rgb(185, 28, 28),
        }
    }
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    let p = palette(dark);
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.bg;
    visuals.extreme_bg_color = p.surface;
    visuals.override_text_color = Some(p.text);
    visuals.widgets.inactive.bg_fill = p.surface;
    visuals.widgets.inactive.weak_bg_fill = p.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.active.bg_fill = p.accent;
    visuals.selection.bg_fill = p.accent;
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    ctx.set_style(style);
}

enum ResultState {
    Empty,
    Success(String),
    Error(String),
}

type PreviewResult = Result<(bool, Vec<ArchiveEntry>), String>;

struct App {
    input_path: String,
    profile: Profile,
    write_index: bool,
    dark_mode: bool,
    busy: bool,
    result: ResultState,
    rx: Option<Receiver<Result<String, String>>>,
    cancel: Option<CancelToken>,
    progress_bytes: Arc<AtomicU64>,
    total_bytes: u64,
    started_at: Option<Instant>,
    context_menu_installed: bool,
    preview_entries: Vec<ArchiveEntry>,
    preview_is_tar: bool,
    preview_rx: Option<Receiver<PreviewResult>>,
}

impl App {
    fn from_args(ctx: &egui::Context, args: &[String], dark_mode: bool) -> Self {
        let mut app = Self {
            input_path: String::new(),
            profile: Profile::Balanced,
            write_index: false,
            dark_mode,
            busy: false,
            result: ResultState::Empty,
            rx: None,
            cancel: None,
            progress_bytes: Arc::new(AtomicU64::new(0)),
            total_bytes: 0,
            started_at: None,
            context_menu_installed: is_context_menu_registered(),
            preview_entries: Vec::new(),
            preview_is_tar: false,
            preview_rx: None,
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
            app.set_source(ctx, PathBuf::from(first));
        }
        app
    }

    fn set_source(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.input_path = path.display().to_string();
        self.launch_preview(ctx, path);
    }

    fn launch_preview(&mut self, ctx: &egui::Context, src: PathBuf) {
        self.preview_entries.clear();
        self.preview_is_tar = false;
        self.preview_rx = None;
        let is_nxc = src
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("nxc"));
        if !is_nxc || !src.is_file() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.preview_rx = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(load_archive_preview(&src));
            ctx.request_repaint();
        });
    }

    fn start_task<F>(
        &mut self,
        ctx: &egui::Context,
        cancel: Option<CancelToken>,
        total_bytes: u64,
        f: F,
    ) where
        F: FnOnce(Arc<AtomicU64>) -> Result<String, String> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let progress = Arc::new(AtomicU64::new(0));
        self.rx = Some(rx);
        self.cancel = cancel;
        self.progress_bytes = Arc::clone(&progress);
        self.total_bytes = total_bytes;
        self.started_at = Some(Instant::now());
        self.busy = true;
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
                Ok(Ok(msg)) => {
                    self.result = ResultState::Success(msg);
                    self.busy = false;
                    self.rx = None;
                    self.cancel = None;
                    self.started_at = None;
                }
                Ok(Err(err)) => {
                    self.result = ResultState::Error(err);
                    self.busy = false;
                    self.rx = None;
                    self.cancel = None;
                    self.started_at = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.result = ResultState::Error("Proses terhenti tiba-tiba.".to_string());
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

        if let Some(rx) = &self.preview_rx {
            match rx.try_recv() {
                Ok(Ok((is_tar, entries))) => {
                    self.preview_is_tar = is_tar;
                    self.preview_entries = entries;
                    self.preview_rx = None;
                }
                Ok(Err(err)) => {
                    self.result = ResultState::Error(err);
                    self.preview_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.preview_rx = None;
                }
            }
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        if let Some(path) = dropped {
            self.set_source(ctx, path);
        }

        let p = palette(self.dark_mode);

        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg).inner_margin(Margin::same(16)))
            .show(ctx, |ui| {
                // Top bar: title + theme toggle + Explorer context menu
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("NexaCompress")
                            .size(18.0)
                            .strong()
                            .color(p.text),
                    );
                    ui.label(RichText::new("0.9").size(12.0).color(p.muted));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let theme_label = if self.dark_mode { "Light" } else { "Dark" };
                        if ui.button(theme_label).clicked() {
                            self.dark_mode = !self.dark_mode;
                            apply_theme(ctx, self.dark_mode);
                        }
                        let ctx_label = if self.context_menu_installed {
                            "Menu Klik Kanan: Aktif"
                        } else {
                            "Pasang Klik Kanan"
                        };
                        if ui.button(ctx_label).clicked() {
                            match toggle_context_menu(self.context_menu_installed) {
                                Ok(state) => {
                                    self.context_menu_installed = state;
                                    self.result = ResultState::Success(if state {
                                        "Menu klik kanan Windows Explorer aktif.".to_string()
                                    } else {
                                        "Menu klik kanan Windows Explorer dihapus.".to_string()
                                    });
                                }
                                Err(err) => self.result = ResultState::Error(err),
                            }
                        }
                    });
                });

                ui.separator();

                // Source picker row (flat, full width)
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Sumber:").strong().color(p.text));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.input_path)
                            .hint_text("Seret file atau folder ke sini...")
                            .desired_width(ui.available_width() - 155.0),
                    );
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("File..."))
                        .clicked()
                    {
                        if let Some(path) = rfd::FileDialog::new().pick_file() {
                            self.set_source(ctx, path);
                        }
                    }
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Folder..."))
                        .clicked()
                    {
                        if let Some(path) = rfd::FileDialog::new().pick_folder() {
                            self.set_source(ctx, path);
                        }
                    }
                });

                // Source info line
                let trimmed_owned = self.input_path.trim().to_string();
                let trimmed = trimmed_owned.as_str();
                let source_summary = if trimmed.is_empty() {
                    "Belum ada file atau folder dipilih.".to_string()
                } else {
                    let path = Path::new(trimmed);
                    if path.is_dir() {
                        "Folder siap dikompres menjadi arsip .nxc".to_string()
                    } else if let Ok(m) = std::fs::metadata(path) {
                        format!(
                            "File ({:.2} MiB / {} bytes)",
                            m.len() as f64 / (1024.0 * 1024.0),
                            m.len()
                        )
                    } else {
                        "Path tidak ditemukan di disk.".to_string()
                    }
                };
                ui.label(RichText::new(source_summary).size(12.0).color(p.muted));

                ui.add_space(4.0);

                // Profile strip + primary action bar
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Profil:").strong().color(p.text));
                    ui.selectable_value(&mut self.profile, Profile::Fast, "Fast");
                    ui.selectable_value(&mut self.profile, Profile::Balanced, "Balanced");
                    ui.selectable_value(&mut self.profile, Profile::Max, "Max");
                    ui.separator();
                    ui.checkbox(&mut self.write_index, "Seekable index");
                });

                let profile_hint = match self.profile {
                    Profile::Fast => "Fast: paling cepat (RLE / LZ 1-slot), lewati file terkompresi.",
                    Profile::Balanced => {
                        "Balanced: kompromi ukuran & kecepatan (LZ + Huffman, default)."
                    }
                    Profile::Max => "Max: pencarian terdalam (LZ lazy + rANS + Delta/Shuffle).",
                };
                ui.label(RichText::new(profile_hint).size(12.0).color(p.muted));

                ui.add_space(4.0);
                let has_path = !trimmed.is_empty();
                let enabled = !self.busy && has_path;

                ui.horizontal(|ui| {
                    let compress_btn = egui::Button::new(
                        RichText::new("Compress...").strong().color(Color32::WHITE),
                    )
                    .fill(p.accent);
                    if ui.add_enabled(enabled, compress_btn).clicked() {
                        let src = PathBuf::from(trimmed);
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
                        let src = PathBuf::from(trimmed);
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
                            if let Some(dst) = rfd::FileDialog::new().set_file_name(stem).save_file()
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
                        let src = PathBuf::from(trimmed);
                        self.start_task(ctx, None, 0, move |_| run_info(&src));
                    }
                    if ui.add_enabled(enabled, egui::Button::new("Test")).clicked() {
                        let src = PathBuf::from(trimmed);
                        self.start_task(ctx, None, 0, move |_| run_test(&src));
                    }
                    if ui
                        .add_enabled(enabled, egui::Button::new("Benchmark"))
                        .clicked()
                    {
                        let src = PathBuf::from(trimmed);
                        self.start_task(ctx, None, 0, move |_| run_benchmark(&src));
                    }

                    if self.busy {
                        if let Some(token) = &self.cancel {
                            let cancel_btn =
                                egui::Button::new(RichText::new("Cancel").color(Color32::WHITE))
                                    .fill(p.danger);
                            if ui.add(cancel_btn).clicked() {
                                token.cancel();
                            }
                        }
                    }
                });

                ui.separator();

                // Progress / Result panel (explicit loading, empty, error, success states)
                if self.busy {
                    let done = self.progress_bytes.load(Ordering::Relaxed);
                    let secs = self
                        .started_at
                        .map(|t| t.elapsed().as_secs_f32())
                        .unwrap_or(0.0);
                    if self.total_bytes > 0 {
                        let frac = (done as f32 / self.total_bytes as f32).clamp(0.0, 1.0);
                        ui.add(egui::ProgressBar::new(frac).fill(p.accent).text(format!(
                            "{:.1} / {:.1} MiB ({:.0}%) - {secs:.1}s",
                            done as f64 / (1024.0 * 1024.0),
                            self.total_bytes as f64 / (1024.0 * 1024.0),
                            frac * 100.0
                        )));
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "Memproses {:.1} MiB ({secs:.1}s)...",
                                done as f64 / (1024.0 * 1024.0)
                            ))
                            .color(p.accent),
                        );
                    }
                }

                Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_min_size(egui::vec2(
                            ui.available_width(),
                            ui.available_height().max(120.0),
                        ));
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            if self.preview_rx.is_some() {
                                ui.label(RichText::new("Memuat daftar isi arsip...").color(p.accent));
                            }
                            if !self.preview_entries.is_empty() {
                                let total: u64 = self.preview_entries.iter().map(|e| e.size).sum();
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Isi Arsip: {} item ({})",
                                            self.preview_entries.len(),
                                            format_bytes(total)
                                        ))
                                        .strong()
                                        .color(p.text),
                                    );
                                    if ui
                                        .add_enabled(!self.busy, egui::Button::new("Extract Here"))
                                        .clicked()
                                    {
                                        let src = PathBuf::from(self.input_path.trim());
                                        self.launch_auto_extract(ctx, src);
                                    }
                                });
                                ui.separator();

                                let src_arc = PathBuf::from(self.input_path.trim());
                                let is_tar = self.preview_is_tar;
                                let mut pending_action: Option<(String, PathBuf, bool)> = None;
                                for entry in &self.preview_entries {
                                    ui.horizontal(|ui| {
                                        let (tag, tag_col) = if entry.is_dir {
                                            ("[DIR]", p.muted)
                                        } else {
                                            ("[FILE]", p.accent)
                                        };
                                        ui.label(RichText::new(tag).monospace().color(tag_col));
                                        ui.label(RichText::new(&entry.path).monospace().color(p.text));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if !entry.is_dir {
                                                    let file_name = Path::new(&entry.path)
                                                        .file_name()
                                                        .and_then(|s| s.to_str())
                                                        .unwrap_or("extracted")
                                                        .to_string();
                                                    if ui
                                                        .add_enabled(
                                                            !self.busy,
                                                            egui::Button::new("Save..."),
                                                        )
                                                        .clicked()
                                                    {
                                                        if let Some(dst) = rfd::FileDialog::new()
                                                            .set_file_name(&file_name)
                                                            .save_file()
                                                        {
                                                            pending_action =
                                                                Some((entry.path.clone(), dst, false));
                                                        }
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            !self.busy,
                                                            egui::Button::new("Open"),
                                                        )
                                                        .clicked()
                                                    {
                                                        let tmp = std::env::temp_dir()
                                                            .join("NexaCompressPreview")
                                                            .join(&file_name);
                                                        pending_action =
                                                            Some((entry.path.clone(), tmp, true));
                                                    }
                                                    ui.label(
                                                        RichText::new(format_bytes(entry.size))
                                                            .monospace()
                                                            .color(p.muted),
                                                    );
                                                }
                                            },
                                        );
                                    });
                                }
                                if let Some((ep, dst, open_after)) = pending_action {
                                    self.start_task(ctx, None, 0, move |_| {
                                        extract_preview_entry(&src_arc, is_tar, &ep, &dst)?;
                                        if open_after {
                                            open_with_os(&dst)?;
                                            Ok(format!("Membuka {} ({})", ep, dst.display()))
                                        } else {
                                            Ok(format!("Berhasil ekstrak {} ke {}", ep, dst.display()))
                                        }
                                    });
                                }
                                ui.separator();
                            }

                            match &self.result {
                                ResultState::Empty if self.preview_entries.is_empty() && self.preview_rx.is_none() => {
                                    ui.label(
                                        RichText::new(
                                            "Pilih file atau folder di atas, lalu klik Compress, Extract, Info, Test, atau Benchmark.",
                                        )
                                        .color(p.muted),
                                    );
                                }
                                ResultState::Empty => {}
                                ResultState::Success(text) => {
                                    ui.label(RichText::new(text).monospace().color(p.text));
                                }
                                ResultState::Error(err) => {
                                    ui.label(
                                        RichText::new(format!("Gagal: {err}"))
                                            .monospace()
                                            .color(Color32::from_rgb(239, 68, 68)),
                                    );
                                }
                            }
                        });
                    });
            });
    }
}

fn default_compress_dest(src: &Path) -> PathBuf {
    let parent = src.parent().unwrap_or_else(|| Path::new("."));
    let base = src.file_name().and_then(|s| s.to_str()).unwrap_or("output");
    parent.join(format!("{base}.nxc"))
}

fn load_archive_preview(src: &Path) -> Result<(bool, Vec<ArchiveEntry>), String> {
    let engine = Compressor::new(Limits::default()).map_err(|e| e.to_string())?;
    if engine.is_tar_archive(src).map_err(|e| e.to_string())? {
        let entries = engine.list_dir_entries(src).map_err(|e| e.to_string())?;
        Ok((true, entries))
    } else {
        let f = std::fs::File::open(src).map_err(|e| e.to_string())?;
        let info = engine
            .inspect_reader(std::io::BufReader::new(f))
            .map_err(|e| e.to_string())?;
        let name = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_string();
        Ok((
            false,
            vec![ArchiveEntry {
                path: name,
                size: info.total_uncompressed,
                is_dir: false,
            }],
        ))
    }
}

fn extract_preview_entry(
    src: &Path,
    is_tar: bool,
    entry_path: &str,
    dst: &Path,
) -> Result<(), String> {
    let engine = Compressor::new(Limits::default()).map_err(|e| e.to_string())?;
    if is_tar {
        engine
            .extract_dir_entry(src, entry_path, dst)
            .map_err(|e| e.to_string())
    } else {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        engine
            .decompress_file(src, dst)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn open_with_os(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &path.display().to_string()])
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.2} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn run_auto_extract(
    src: &Path,
    cancel: &CancelToken,
    progress: &AtomicU64,
) -> Result<String, String> {
    let engine =
        Compressor::new(Limits::for_policy(ResourcePolicy::Normal)).map_err(|e| e.to_string())?;
    let parent = src.parent().unwrap_or_else(|| Path::new("."));
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("extracted");
    if engine.is_tar_archive(src).map_err(|e| e.to_string())? {
        run_decompress_dir(src, &parent.join(stem), cancel, progress)
    } else {
        run_decompress(src, &parent.join(stem), cancel, progress)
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
    let gui_str = exe.display().to_string();

    for root in [
        r"HKCU\Software\Classes\*\shell\NexaCompress",
        r"HKCU\Software\Classes\Directory\shell\NexaCompress",
    ] {
        reg_add(root, Some("MUIVerb"), "NexaCompress")?;
        reg_add(root, Some("Icon"), &gui_str)?;
        reg_add(root, Some("SubCommands"), "")?;

        let s1 = format!(r"{root}\shell\01_fast");
        reg_add(&s1, None, "Compress (Fast) -> .nxc")?;
        reg_add(
            &format!(r"{s1}\command"),
            None,
            &format!("\"{gui_str}\" --bg-compress \"%1\" fast"),
        )?;

        let s2 = format!(r"{root}\shell\02_balanced");
        reg_add(&s2, None, "Compress (Balanced) -> .nxc")?;
        reg_add(
            &format!(r"{s2}\command"),
            None,
            &format!("\"{gui_str}\" --bg-compress \"%1\" balanced"),
        )?;

        let s3 = format!(r"{root}\shell\03_max");
        reg_add(&s3, None, "Compress (Max) -> .nxc")?;
        reg_add(
            &format!(r"{s3}\command"),
            None,
            &format!("\"{gui_str}\" --bg-compress \"%1\" max"),
        )?;

        let s4 = format!(r"{root}\shell\04_gui");
        reg_add(&s4, None, "Open in NexaCompress...")?;
        reg_add(
            &format!(r"{s4}\command"),
            None,
            &format!("\"{gui_str}\" \"%1\""),
        )?;
    }

    reg_add(r"HKCU\Software\Classes\.nxc", None, "NexaCompress.Archive")?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive",
        None,
        "NexaCompress Archive",
    )?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive\shell",
        None,
        "02_gui",
    )?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive\shell\01_extract",
        None,
        "Extract here (NexaCompress)",
    )?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive\shell\01_extract\command",
        None,
        &format!("\"{gui_str}\" --bg-extract \"%1\""),
    )?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive\shell\02_gui",
        None,
        "Open in NexaCompress...",
    )?;
    reg_add(
        r"HKCU\Software\Classes\NexaCompress.Archive\shell\02_gui\command",
        None,
        &format!("\"{gui_str}\" \"%1\""),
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
) -> Result<String, String> {
    let t0 = Instant::now();
    let limits = Limits::for_policy(ResourcePolicy::Normal);
    let chunk_size = limits.max_chunk_size.min(1024 * 1024);
    let s = Compressor::with_options(limits, profile, chunk_size, write_index)
        .and_then(|e| e.compress_dir(src_dir, dst, Some(cancel), Some(progress)))
        .map_err(|e| e.to_string())?;
    let pct = if s.total_uncompressed == 0 {
        100.0
    } else {
        (s.total_stream_bytes as f64 / s.total_uncompressed as f64) * 100.0
    };
    // JPG/MP4/ZIP are already compressed; tell the user a tiny gain is expected, not a bug.
    let hint = if pct >= 90.0 { "\nInfo  : data sudah terkompresi (JPG/MP4/ZIP), hasil kecil itu normal" } else { "" };
    Ok(format!(
        "Kompresi folder selesai ({:.2}s)\nInput : {} bytes\nOutput: {} bytes ({pct:.1}%){hint}\nChunks: {}\nTujuan: {}",
        t0.elapsed().as_secs_f64(),
        s.total_uncompressed,
        s.total_stream_bytes,
        s.chunk_count,
        dst.display()
    ))
}

fn run_decompress_dir(
    src: &Path,
    dst_dir: &Path,
    cancel: &CancelToken,
    progress: &AtomicU64,
) -> Result<String, String> {
    let t0 = Instant::now();
    let limits = Limits::for_policy(ResourcePolicy::Normal);
    let s = Compressor::new(limits)
        .and_then(|e| e.decompress_dir(src, dst_dir, Some(cancel), Some(progress)))
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "Ekstrak folder selesai ({:.2}s)\nArsip : {} bytes\nOutput: {} bytes\nChunks: {}\nFolder: {}",
        t0.elapsed().as_secs_f64(),
        s.total_stream_bytes,
        s.total_uncompressed,
        s.chunk_count,
        dst_dir.display()
    ))
}

fn run_compress(
    src: &Path,
    dst: &Path,
    profile: Profile,
    write_index: bool,
    cancel: &CancelToken,
    progress: &AtomicU64,
) -> Result<String, String> {
    let t0 = Instant::now();
    let limits = Limits::for_policy(ResourcePolicy::Normal);
    let chunk_size = limits.max_chunk_size.min(1024 * 1024);
    let s = Compressor::with_options(limits, profile, chunk_size, write_index)
        .and_then(|e| {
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
                Ok(st) => {
                    std::fs::rename(&tmp, dst)?;
                    Ok(st)
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&tmp);
                    Err(err)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let pct = if s.total_uncompressed == 0 {
        100.0
    } else {
        (s.total_stream_bytes as f64 / s.total_uncompressed as f64) * 100.0
    };
    // JPG/MP4/ZIP are already compressed; tell the user a tiny gain is expected, not a bug.
    let hint = if pct >= 90.0 { "\nInfo  : data sudah terkompresi (JPG/MP4/ZIP), hasil kecil itu normal" } else { "" };
    Ok(format!(
        "Kompresi selesai ({:.2}s)\nInput : {} bytes\nOutput: {} bytes ({pct:.1}%){hint}\nChunks: {}\nTujuan: {}",
        t0.elapsed().as_secs_f64(),
        s.total_uncompressed,
        s.total_stream_bytes,
        s.chunk_count,
        dst.display()
    ))
}

fn run_decompress(
    src: &Path,
    dst: &Path,
    cancel: &CancelToken,
    progress: &AtomicU64,
) -> Result<String, String> {
    let t0 = Instant::now();
    let limits = Limits::for_policy(ResourcePolicy::Normal);
    let s = Compressor::new(limits)
        .and_then(|e| {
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
                Ok(st) => {
                    std::fs::rename(&tmp, dst)?;
                    Ok(st)
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&tmp);
                    Err(err)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "Ekstrak selesai ({:.2}s)\nArsip : {} bytes\nOutput: {} bytes\nChunks: {}\nTujuan: {}",
        t0.elapsed().as_secs_f64(),
        s.total_stream_bytes,
        s.total_uncompressed,
        s.chunk_count,
        dst.display()
    ))
}

fn run_info(src: &Path) -> Result<String, String> {
    let i = Compressor::new(Limits::for_policy(ResourcePolicy::Normal))
        .and_then(|e| e.inspect_file(src))
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "Format        : {}.{}\nChunks        : {}\nUncompressed  : {} bytes\nPayload       : {} bytes\nMax chunk size: {} bytes\nBLAKE3 digest : {}\nSeekable index: {}",
        i.header.format_major,
        i.header.format_minor,
        i.chunk_count,
        i.total_uncompressed,
        i.total_payload_bytes,
        i.header.max_chunk_size,
        i.has_digest,
        i.has_index,
    ))
}

fn run_test(src: &Path) -> Result<String, String> {
    let s = Compressor::new(Limits::for_policy(ResourcePolicy::Normal))
        .and_then(|e| e.test_file(src))
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "Integritas OK\nChunks      : {}\nUncompressed: {} bytes",
        s.chunk_count, s.total_uncompressed
    ))
}

fn run_benchmark(src: &Path) -> Result<String, String> {
    let data = std::fs::read(src).map_err(|e| e.to_string())?;
    let r = nxc_bench::benchmark_bytes(&data, 3).map_err(|e| e.to_string())?;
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
    Ok(out)
}
