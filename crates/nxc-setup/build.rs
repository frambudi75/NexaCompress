//! Build script checking whether release binaries are available to embed.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_embedded_bins)");
    let root = std::path::Path::new("../../target/release");
    let ready = ["nxc.exe", "nxc-gui.exe", "nxc-service.exe"]
        .iter()
        .all(|f| root.join(f).exists());
    if ready {
        println!("cargo:rustc-cfg=has_embedded_bins");
    }
    println!("cargo:rerun-if-changed=../../target/release/nxc.exe");
    println!("cargo:rerun-if-changed=../../target/release/nxc-gui.exe");
    println!("cargo:rerun-if-changed=../../target/release/nxc-service.exe");
}
