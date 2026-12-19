//! Embeds the Windows application icon into `nxc-gui.exe` when `windres` is available.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=../../installer/nexacompress.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res = out_dir.join("nxc_gui_icon.o");
    let status = Command::new("windres")
        .args(["-O", "coff", "app.rc", "-o"])
        .arg(&res)
        .status();
    if let Ok(st) = status {
        if st.success() {
            println!("cargo:rustc-link-arg-bins={}", res.display());
        }
    }
}
