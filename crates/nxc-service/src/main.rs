//! Binary entry point for `nxc-service`.

use std::path::PathBuf;
use std::process::ExitCode;

use nxc_service::{ServiceConfig, ServiceState, serve};

fn main() -> ExitCode {
    let addr = std::env::var("NXC_BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_string());
    let auth_token = std::env::var("NXC_SERVICE_TOKEN").unwrap_or_default();
    if auth_token.is_empty() {
        eprintln!("error: NXC_SERVICE_TOKEN must be set");
        return ExitCode::FAILURE;
    }
    let work_dir = std::env::var("NXC_WORK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("nxc-service"));
    let audit_log_path = std::env::var("NXC_AUDIT_LOG")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let config = ServiceConfig {
        auth_token,
        work_dir,
        audit_log_path,
        ..ServiceConfig::default()
    };

    let Ok(state) = ServiceState::new(config) else {
        eprintln!("error: failed to initialize service state");
        return ExitCode::FAILURE;
    };
    eprintln!("nxc-service listening on {addr}");
    if let Err(err) = serve(&addr, state) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
