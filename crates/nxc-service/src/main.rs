//! Binary entry point for `nxc-service`.

use std::path::PathBuf;
use std::process::ExitCode;

use nxc_service::{ServiceConfig, ServiceState, TokenPolicy, TokenRole, serve};

fn main() -> ExitCode {
    let addr = std::env::var("NXC_BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_string());
    let auth_token = std::env::var("NXC_SERVICE_TOKEN").unwrap_or_default();
    let token_policies =
        parse_token_policies(&std::env::var("NXC_SERVICE_TOKENS").unwrap_or_default());
    if auth_token.is_empty() && token_policies.is_empty() {
        eprintln!("error: NXC_SERVICE_TOKEN or NXC_SERVICE_TOKENS must be set");
        return ExitCode::FAILURE;
    }
    let work_dir = std::env::var("NXC_WORK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("nxc-service"));
    let audit_log_path = std::env::var("NXC_AUDIT_LOG")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let max_memory_bytes = std::env::var("NXC_MAX_MEMORY_MB")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .map(|mb| mb.saturating_mul(1024 * 1024))
        .unwrap_or(512 * 1024 * 1024);

    let config = ServiceConfig {
        auth_token,
        token_policies,
        work_dir,
        audit_log_path,
        max_memory_bytes,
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

fn parse_token_policies(raw: &str) -> Vec<TokenPolicy> {
    raw.split(',')
        .filter_map(|entry| {
            let mut parts = entry.trim().splitn(3, ':');
            let user_id = parts.next()?.trim();
            let role_str = parts.next()?.trim();
            let token = parts.next()?.trim();
            if user_id.is_empty() || token.is_empty() {
                return None;
            }
            let role = match role_str {
                "readonly" | "ro" => TokenRole::ReadOnly,
                "readwrite" | "rw" => TokenRole::ReadWrite,
                _ => return None,
            };
            Some(TokenPolicy {
                user_id: user_id.to_string(),
                token: token.to_string(),
                role,
            })
        })
        .collect()
}
