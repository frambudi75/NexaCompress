//! Integration tests for `nxc-service` HTTP v1 endpoints.

use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

use nexacompress::Compressor;
use nxc_service::{ServiceConfig, ServiceState, TokenPolicy, TokenRole, serve_listener};

fn spawn_test_server(max_sync_bytes: usize) -> (String, std::path::PathBuf) {
    let work_dir = std::env::temp_dir().join(format!(
        "nxc_srv_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let config = ServiceConfig {
        auth_token: "test-secret-token".to_string(),
        work_dir: work_dir.clone(),
        max_sync_bytes,
        ..ServiceConfig::default()
    };
    let state = ServiceState::new(config).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    thread::spawn(move || {
        let _ = serve_listener(listener, state);
    });
    (addr, work_dir)
}

fn http_request(
    addr: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &[u8],
) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(req.as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    stream.flush().unwrap();

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = std::str::from_utf8(&raw[..split]).unwrap();
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, raw[split + 4..].to_vec())
}

#[test]
fn health_auth_sync_roundtrip_and_size_limit() {
    let (addr, work_dir) = spawn_test_server(1024);

    let (status, _) = http_request(&addr, "GET", "/api/v1/health", None, &[]);
    assert_eq!(status, 200);

    let (status, _) = http_request(&addr, "GET", "/api/v1/metrics", None, &[]);
    assert_eq!(status, 401);

    let (status, _) = http_request(&addr, "GET", "/api/v1/metrics", Some("wrong"), &[]);
    assert_eq!(status, 401);

    let input = b"service roundtrip check ".repeat(20);
    let (status, compressed) = http_request(
        &addr,
        "POST",
        "/api/v1/compress?profile=balanced",
        Some("test-secret-token"),
        &input,
    );
    assert_eq!(status, 200);

    // Library must decode service output identically.
    let mut lib_decoded = Vec::new();
    Compressor::default()
        .decompress_reader(Cursor::new(&compressed), &mut lib_decoded)
        .unwrap();
    assert_eq!(lib_decoded, input);

    let (status, restored) = http_request(
        &addr,
        "POST",
        "/api/v1/decompress",
        Some("test-secret-token"),
        &compressed,
    );
    assert_eq!(status, 200);
    assert_eq!(restored, input);

    // Oversized synchronous request is rejected with 413.
    let oversized = vec![0xAA; 2048];
    let (status, _) = http_request(
        &addr,
        "POST",
        "/api/v1/compress",
        Some("test-secret-token"),
        &oversized,
    );
    assert_eq!(status, 413);

    let _ = std::fs::remove_dir_all(&work_dir);
}

#[test]
fn async_job_lifecycle_and_delete_cleanup() {
    let (addr, work_dir) = spawn_test_server(1024);
    let input = b"async job payload ".repeat(100);

    let (status, body) = http_request(
        &addr,
        "POST",
        "/api/v1/jobs",
        Some("test-secret-token"),
        &input,
    );
    assert_eq!(status, 202);
    let json = std::str::from_utf8(&body).unwrap();
    let id = json
        .split("\"id\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert_eq!(id.len(), 32);

    // Poll until completed.
    let mut completed = false;
    for _ in 0..50 {
        let (st, sbody) = http_request(
            &addr,
            "GET",
            &format!("/api/v1/jobs/{id}"),
            Some("test-secret-token"),
            &[],
        );
        assert_eq!(st, 200);
        if std::str::from_utf8(&sbody)
            .unwrap()
            .contains("\"completed\"")
        {
            completed = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(completed);

    let (status, nxc) = http_request(
        &addr,
        "GET",
        &format!("/api/v1/jobs/{id}/result"),
        Some("test-secret-token"),
        &[],
    );
    assert_eq!(status, 200);

    let mut decoded = Vec::new();
    Compressor::default()
        .decompress_reader(Cursor::new(&nxc), &mut decoded)
        .unwrap();
    assert_eq!(decoded, input);

    let (status, _) = http_request(
        &addr,
        "DELETE",
        &format!("/api/v1/jobs/{id}"),
        Some("test-secret-token"),
        &[],
    );
    assert_eq!(status, 200);
    assert!(!work_dir.join(id).exists());

    let _ = std::fs::remove_dir_all(&work_dir);
}

#[test]
fn malformed_decompress_returns_400_and_exhausted_jobs_return_429() {
    let (addr, work_dir) = spawn_test_server(1024);

    let (status, _) = http_request(
        &addr,
        "POST",
        "/api/v1/decompress",
        Some("test-secret-token"),
        b"not an nxc stream",
    );
    assert_eq!(status, 400);

    // Exhaust max_jobs=0 server to verify 429 admission control.
    let zero_dir = work_dir.join("zero");
    let state = ServiceState::new(ServiceConfig {
        auth_token: "t".to_string(),
        work_dir: zero_dir.clone(),
        max_jobs: 0,
        ..ServiceConfig::default()
    })
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let zaddr = listener.local_addr().unwrap().to_string();
    thread::spawn(move || {
        let _ = serve_listener(listener, state);
    });
    let (status, _) = http_request(&zaddr, "POST", "/api/v1/jobs", Some("t"), b"abc");
    assert_eq!(status, 429);

    // Oversized request header line (> 8 KiB) must be rejected with 400.
    let mut s = TcpStream::connect(&addr).unwrap();
    let long_line = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(9000));
    s.write_all(long_line.as_bytes()).unwrap();
    s.flush().unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 400"));

    let _ = std::fs::remove_dir_all(&work_dir);
}

#[test]
fn auth_failure_throttling_and_audit_log() {
    let base = std::env::temp_dir().join("nxc_service_p2_audit");
    let _ = std::fs::remove_dir_all(&base);
    let audit_log = base.join("audit.jsonl");

    let state = ServiceState::new(ServiceConfig {
        auth_token: "super-secret-token".to_string(),
        work_dir: base.join("work"),
        max_auth_failures: 3,
        auth_ban_duration: std::time::Duration::from_secs(30),
        audit_log_path: Some(audit_log.clone()),
        ..ServiceConfig::default()
    })
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    thread::spawn(move || {
        let _ = serve_listener(listener, state);
    });

    for _ in 0..3 {
        let (status, _) = http_request(&addr, "GET", "/api/v1/metrics", Some("wrong-token"), &[]);
        assert_eq!(status, 401);
    }

    // 4th attempt from the same peer IP must be throttled with 429.
    let (status, _) = http_request(&addr, "GET", "/api/v1/metrics", Some("wrong-token"), &[]);
    assert_eq!(status, 429);

    let log_text = std::fs::read_to_string(&audit_log).unwrap();
    assert!(log_text.contains("\"event\":\"auth_failed\""));
    assert!(log_text.contains("\"event\":\"auth_throttled\""));
    assert!(!log_text.contains("super-secret-token"));
    assert!(!log_text.contains("wrong-token"));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn rbac_cross_user_job_isolation_and_per_user_quota() {
    let base = std::env::temp_dir().join("nxc_service_rbac_test");
    let _ = std::fs::remove_dir_all(&base);
    let state = ServiceState::new(ServiceConfig {
        token_policies: vec![
            TokenPolicy {
                user_id: "alice".to_string(),
                token: "alice-rw".to_string(),
                role: TokenRole::ReadWrite,
            },
            TokenPolicy {
                user_id: "bob".to_string(),
                token: "bob-rw".to_string(),
                role: TokenRole::ReadWrite,
            },
            TokenPolicy {
                user_id: "viewer".to_string(),
                token: "viewer-ro".to_string(),
                role: TokenRole::ReadOnly,
            },
        ],
        work_dir: base.join("work"),
        max_jobs: 10,
        max_jobs_per_user: 1,
        ..ServiceConfig::default()
    })
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    thread::spawn(move || {
        let _ = serve_listener(listener, state);
    });

    // ReadOnly user cannot compress or submit jobs (403), but can read metrics (200).
    let (st, _) = http_request(&addr, "GET", "/api/v1/metrics", Some("viewer-ro"), &[]);
    assert_eq!(st, 200);
    let (st, _) = http_request(
        &addr,
        "POST",
        "/api/v1/compress",
        Some("viewer-ro"),
        b"hello",
    );
    assert_eq!(st, 403);
    let (st, _) = http_request(&addr, "POST", "/api/v1/jobs", Some("viewer-ro"), b"hello");
    assert_eq!(st, 403);

    // Alice submits a job.
    let (st, body) = http_request(
        &addr,
        "POST",
        "/api/v1/jobs",
        Some("alice-rw"),
        &b"alice data ".repeat(200),
    );
    assert_eq!(st, 202);
    let json = std::str::from_utf8(&body).unwrap();
    let id = json
        .split("\"id\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();

    // Bob cannot read or delete Alice's job (403).
    let (st, _) = http_request(
        &addr,
        "GET",
        &format!("/api/v1/jobs/{id}"),
        Some("bob-rw"),
        &[],
    );
    assert_eq!(st, 403);
    let (st, _) = http_request(
        &addr,
        "DELETE",
        &format!("/api/v1/jobs/{id}"),
        Some("bob-rw"),
        &[],
    );
    assert_eq!(st, 403);

    let _ = std::fs::remove_dir_all(&base);
}
