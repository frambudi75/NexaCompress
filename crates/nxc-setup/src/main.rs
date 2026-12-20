//! Standalone Windows GUI installer and uninstaller for NexaCompress.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("nxc-setup is a Windows-only installer.");
}

#[cfg(windows)]
fn main() -> eframe::Result {
    windows_app::run()
}

#[cfg(windows)]
mod windows_app {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};

    #[cfg(has_embedded_bins)]
    const NXC_CLI: &[u8] = include_bytes!("../../../target/release/nxc.exe");
    #[cfg(has_embedded_bins)]
    const NXC_GUI: &[u8] = include_bytes!("../../../target/release/nxc-gui.exe");
    #[cfg(has_embedded_bins)]
    const NXC_SRV: &[u8] = include_bytes!("../../../target/release/nxc-service.exe");

    #[cfg(not(has_embedded_bins))]
    const NXC_CLI: &[u8] = &[];
    #[cfg(not(has_embedded_bins))]
    const NXC_GUI: &[u8] = &[];
    #[cfg(not(has_embedded_bins))]
    const NXC_SRV: &[u8] = &[];

    pub fn run() -> eframe::Result {
        let uninstall_mode = std::env::args().any(|a| a == "--uninstall");
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([520.0, 390.0])
                .with_resizable(false),
            ..Default::default()
        };
        eframe::run_native(
            "NexaCompress Setup",
            options,
            Box::new(move |cc| {
                apply_theme(&cc.egui_ctx);
                Ok(Box::new(SetupApp::new(uninstall_mode)))
            }),
        )
    }

    fn apply_theme(ctx: &egui::Context) {
        ctx.set_theme(egui::Theme::Dark);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(24, 24, 27);
        visuals.override_text_color = Some(Color32::from_rgb(244, 244, 245));
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(39, 39, 42);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(63, 63, 70);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(4);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(4);
        ctx.set_visuals(visuals);
    }

    struct SetupApp {
        install_dir: PathBuf,
        add_path: bool,
        shortcuts: bool,
        context_menu: bool,
        installed: bool,
        status: String,
    }

    impl SetupApp {
        fn new(uninstall_mode: bool) -> Self {
            let local_app = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
            let install_dir = PathBuf::from(local_app).join("NexaCompress");
            let mut app = Self {
                installed: install_dir.join("nxc-gui.exe").exists(),
                install_dir,
                add_path: true,
                shortcuts: true,
                context_menu: true,
                status: "Siap memasang NexaCompress 0.9.1.".to_string(),
            };
            if uninstall_mode {
                app.status = match do_uninstall(&app.install_dir) {
                    Ok(()) => {
                        app.installed = false;
                        "NexaCompress berhasil di-uninstall.".to_string()
                    }
                    Err(e) => format!("Error uninstall: {e}"),
                };
            }
            app
        }
    }

    impl eframe::App for SetupApp {
        fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(Color32::from_rgb(24, 24, 27))
                        .inner_margin(Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("NexaCompress 0.9.1 Setup")
                            .size(20.0)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.label(
                        RichText::new(format!("Folder tujuan: {}", self.install_dir.display()))
                            .size(12.0)
                            .color(Color32::from_rgb(148, 163, 184)),
                    );
                    ui.add_space(10.0);

                    Frame::new()
                        .fill(Color32::from_rgb(39, 39, 42))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(63, 63, 70)))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.checkbox(&mut self.add_path, "Tambahkan nxc CLI ke User PATH");
                            ui.checkbox(&mut self.shortcuts, "Buat shortcut Desktop & Start Menu");
                            ui.checkbox(
                                &mut self.context_menu,
                                "Pasang menu klik kanan Windows Explorer & asosiasi .nxc",
                            );
                        });

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        let btn_text = if self.installed {
                            "Update / Reinstall"
                        } else {
                            "Install Sekarang"
                        };
                        let install_btn = egui::Button::new(
                            RichText::new(btn_text).strong().color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(2, 132, 199));
                        if ui.add(install_btn).clicked() {
                            match do_install(
                                &self.install_dir,
                                self.add_path,
                                self.shortcuts,
                                self.context_menu,
                            ) {
                                Ok(()) => {
                                    self.installed = true;
                                    self.status = format!(
                                        "Berhasil terpasang di {}",
                                        self.install_dir.display()
                                    );
                                }
                                Err(e) => self.status = format!("Error install: {e}"),
                            }
                        }

                        if self.installed {
                            if ui.button("Buka NexaCompress").clicked() {
                                let _ = Command::new(self.install_dir.join("nxc-gui.exe")).spawn();
                            }
                            let uninst_btn =
                                egui::Button::new(RichText::new("Uninstall").color(Color32::WHITE))
                                    .fill(Color32::from_rgb(185, 28, 28));
                            if ui.add(uninst_btn).clicked() {
                                match do_uninstall(&self.install_dir) {
                                    Ok(()) => {
                                        self.installed = false;
                                        self.status =
                                            "NexaCompress telah di-uninstall.".to_string();
                                    }
                                    Err(e) => self.status = format!("Error uninstall: {e}"),
                                }
                            }
                        }
                    });

                    ui.add_space(12.0);
                    ui.separator();
                    ui.label(
                        RichText::new(&self.status)
                            .size(12.5)
                            .color(Color32::from_rgb(56, 189, 248)),
                    );
                });
        }
    }

    fn do_install(
        dir: &Path,
        add_path: bool,
        shortcuts: bool,
        context_menu: bool,
    ) -> Result<(), String> {
        if NXC_CLI.is_empty() || NXC_GUI.is_empty() || NXC_SRV.is_empty() {
            return Err(
                "Release binaries not embedded; build nxc, nxc-gui, nxc-service first.".into(),
            );
        }
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        fs::write(dir.join("nxc.exe"), NXC_CLI).map_err(|e| e.to_string())?;
        fs::write(dir.join("nxc-gui.exe"), NXC_GUI).map_err(|e| e.to_string())?;
        fs::write(dir.join("nxc-service.exe"), NXC_SRV).map_err(|e| e.to_string())?;
        if let Ok(self_exe) = std::env::current_exe() {
            let _ = fs::copy(self_exe, dir.join("nxc-setup.exe"));
        }

        let gui = dir.join("nxc-gui.exe").display().to_string();
        let setup = dir.join("nxc-setup.exe").display().to_string();

        if add_path {
            let dir_s = dir.display().to_string();
            let ps = format!(
                "$p=[Environment]::GetEnvironmentVariable('Path','User'); if(-not(($p -split ';') -contains '{d}')){{ [Environment]::SetEnvironmentVariable('Path',$(if($p){{\"$p;{d}\"}}else{{'{d}'}}),'User') }}",
                d = dir_s.replace('\'', "''")
            );
            run_ps(&ps)?;
        }

        if shortcuts {
            let ps = format!(
                "$w=New-Object -ComObject WScript.Shell; foreach($d in @([Environment]::GetFolderPath('Desktop'),(Join-Path $env:APPDATA 'Microsoft\\Windows\\Start Menu\\Programs'))){{ $s=$w.CreateShortcut((Join-Path $d 'NexaCompress.lnk')); $s.TargetPath='{g}'; $s.WorkingDirectory='{w}'; $s.Save() }}",
                g = gui.replace('\'', "''"),
                w = dir.display().to_string().replace('\'', "''")
            );
            run_ps(&ps)?;
        }

        if context_menu {
            for root in [
                r"HKCU\Software\Classes\*\shell\NexaCompress",
                r"HKCU\Software\Classes\Directory\shell\NexaCompress",
            ] {
                reg_add(root, Some("MUIVerb"), "NexaCompress")?;
                reg_add(root, Some("Icon"), &gui)?;
                reg_add(root, Some("SubCommands"), "")?;

                let s1 = format!(r"{root}\shell\01_fast");
                reg_add(&s1, None, "Compress (Fast) -> .nxc")?;
                reg_add(
                    &format!(r"{s1}\command"),
                    None,
                    &format!("\"{gui}\" --bg-compress \"%1\" fast"),
                )?;

                let s2 = format!(r"{root}\shell\02_balanced");
                reg_add(&s2, None, "Compress (Balanced) -> .nxc")?;
                reg_add(
                    &format!(r"{s2}\command"),
                    None,
                    &format!("\"{gui}\" --bg-compress \"%1\" balanced"),
                )?;

                let s3 = format!(r"{root}\shell\03_max");
                reg_add(&s3, None, "Compress (Max) -> .nxc")?;
                reg_add(
                    &format!(r"{s3}\command"),
                    None,
                    &format!("\"{gui}\" --bg-compress \"%1\" max"),
                )?;

                let s4 = format!(r"{root}\shell\04_gui");
                reg_add(&s4, None, "Open in NexaCompress...")?;
                reg_add(
                    &format!(r"{s4}\command"),
                    None,
                    &format!("\"{gui}\" \"%1\""),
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
                &format!("\"{gui}\" --bg-extract \"%1\""),
            )?;
            reg_add(
                r"HKCU\Software\Classes\NexaCompress.Archive\shell\02_gui",
                None,
                "Open in NexaCompress...",
            )?;
            reg_add(
                r"HKCU\Software\Classes\NexaCompress.Archive\shell\02_gui\command",
                None,
                &format!("\"{gui}\" \"%1\""),
            )?;
        }

        let uninst_key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\NexaCompress";
        reg_add(uninst_key, Some("DisplayName"), "NexaCompress 0.9.1")?;
        reg_add(uninst_key, Some("DisplayVersion"), "0.9.1")?;
        reg_add(uninst_key, Some("Publisher"), "NexaCompress Authors")?;
        reg_add(uninst_key, Some("DisplayIcon"), &gui)?;
        reg_add(
            uninst_key,
            Some("UninstallString"),
            &format!("\"{setup}\" --uninstall"),
        )?;

        Ok(())
    }

    fn do_uninstall(dir: &Path) -> Result<(), String> {
        for key in [
            r"HKCU\Software\Classes\*\shell\NexaCompress",
            r"HKCU\Software\Classes\Directory\shell\NexaCompress",
            r"HKCU\Software\Classes\.nxc",
            r"HKCU\Software\Classes\NexaCompress.Archive",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\NexaCompress",
        ] {
            let _ = Command::new("reg").args(["delete", key, "/f"]).output();
        }
        let ps = format!(
            "Remove-Item (Join-Path ([Environment]::GetFolderPath('Desktop')) 'NexaCompress.lnk') -Force -EA 0; Remove-Item (Join-Path $env:APPDATA 'Microsoft\\Windows\\Start Menu\\Programs\\NexaCompress.lnk') -Force -EA 0; $p=[Environment]::GetEnvironmentVariable('Path','User'); if($p){{ [Environment]::SetEnvironmentVariable('Path',(($p -split ';' | Where-Object {{ $_ -and $_ -ne '{d}' }}) -join ';'),'User') }}",
            d = dir.display().to_string().replace('\'', "''")
        );
        let _ = run_ps(&ps);
        for exe in ["nxc.exe", "nxc-gui.exe", "nxc-service.exe"] {
            let _ = fs::remove_file(dir.join(exe));
        }
        Ok(())
    }

    fn run_ps(script: &str) -> Result<(), String> {
        let out = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script,
            ])
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }

    fn reg_add(key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
        let mut cmd = Command::new("reg");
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
}
