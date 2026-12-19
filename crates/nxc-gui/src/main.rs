//! Desktop GUI for NexaCompress (Windows & Linux).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use nexacompress::{CancelToken, Compressor, Limits, Profile, ResourcePolicy};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([620.0, 440.0]),
        ..Default::default()
    };
    eframe::run_native(
        "NexaCompress",
        options,
        Box::new(|_cc| Ok(Box::new(App::default()))),
    )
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
}

impl Default for App {
    fn default() -> Self {
        Self {
            input_path: String::new(),
            profile: Profile::Balanced,
            write_index: false,
            busy: false,
            output: "Pilih file atau drag-and-drop ke jendela ini.".to_string(),
            rx: None,
            cancel: None,
            progress_bytes: Arc::new(AtomicU64::new(0)),
            total_bytes: 0,
            started_at: None,
        }
    }
}

impl App {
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

        // Accept drag-and-drop file onto the window.
        let dropped = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        if let Some(path) = dropped {
            self.input_path = path.display().to_string();
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("NexaCompress 0.9");
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.label("Path:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.input_path)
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

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Profile:");
                ui.selectable_value(&mut self.profile, Profile::Fast, "Fast");
                ui.selectable_value(&mut self.profile, Profile::Balanced, "Balanced");
                ui.selectable_value(&mut self.profile, Profile::Max, "Max");
                ui.separator();
                ui.checkbox(&mut self.write_index, "Seekable index");
            });

            ui.add_space(8.0);
            let has_path = !self.input_path.trim().is_empty();
            ui.horizontal(|ui| {
                let enabled = !self.busy && has_path;
                if ui
                    .add_enabled(enabled, egui::Button::new("Compress..."))
                    .clicked()
                {
                    let src = PathBuf::from(self.input_path.trim());
                    let is_dir = src.is_dir();
                    let base = src.file_name().and_then(|s| s.to_str()).unwrap_or("output");
                    let default_name = if is_dir {
                        format!("{base}.tar.nxc")
                    } else {
                        format!("{base}.nxc")
                    };
                    if let Some(dst) = rfd::FileDialog::new()
                        .set_file_name(default_name)
                        .save_file()
                    {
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
                }

                if ui
                    .add_enabled(enabled, egui::Button::new("Decompress..."))
                    .clicked()
                {
                    let src = PathBuf::from(self.input_path.trim());
                    let stem = src
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("restored");
                    if let Some(dst) = rfd::FileDialog::new().set_file_name(stem).save_file() {
                        let token = CancelToken::new();
                        let t_clone = token.clone();
                        self.start_task(ctx, Some(token), 0, move |prog| {
                            run_decompress(&src, &dst, &t_clone, &prog)
                        });
                    }
                }

                if ui
                    .add_enabled(enabled, egui::Button::new("Extract Folder..."))
                    .clicked()
                {
                    let src = PathBuf::from(self.input_path.trim());
                    if let Some(dst_dir) = rfd::FileDialog::new().pick_folder() {
                        let token = CancelToken::new();
                        let t_clone = token.clone();
                        self.start_task(ctx, Some(token), 0, move |prog| {
                            run_decompress_dir(&src, &dst_dir, &t_clone, &prog)
                        });
                    }
                }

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
                        if ui.button("Cancel").clicked() {
                            token.cancel();
                        }
                    }
                }
            });

            if self.busy {
                ui.add_space(6.0);
                let done = self.progress_bytes.load(Ordering::Relaxed);
                let secs = self
                    .started_at
                    .map(|t| t.elapsed().as_secs_f32())
                    .unwrap_or(0.0);
                if self.total_bytes > 0 {
                    let frac = (done as f32 / self.total_bytes as f32).clamp(0.0, 1.0);
                    ui.add(egui::ProgressBar::new(frac).show_percentage().text(format!(
                        "{:.1} / {:.1} MiB ({:.0}%) - {secs:.1}s",
                        done as f64 / (1024.0 * 1024.0),
                        self.total_bytes as f64 / (1024.0 * 1024.0),
                        frac * 100.0
                    )));
                } else {
                    ui.label(format!(
                        "Memproses {:.1} MiB ({secs:.1}s)...",
                        done as f64 / (1024.0 * 1024.0)
                    ));
                }
            }

            ui.add_space(8.0);
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.output)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(12)
                        .interactive(false),
                );
            });
        });
    }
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
