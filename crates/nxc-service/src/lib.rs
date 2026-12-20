//! Standalone HTTP/1.1 service for NexaCompress (`INTEGRATION_DESIGN.md` §4).

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nexacompress::{CancelToken, Compressor, Error, Limits, Profile};

/// Access role assigned to a service Bearer token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenRole {
    /// Can check health/metrics, decompress, and read own jobs.
    ReadOnly,
    /// Full access including compress, job submission, and job deletion.
    ReadWrite,
}

/// Per-user Bearer token policy for `nxc-service`.
#[derive(Debug, Clone)]
pub struct TokenPolicy {
    /// Logical caller identity used for job ownership and audit logs.
    pub user_id: String,
    /// Secret Bearer token.
    pub token: String,
    /// Role granted to this token.
    pub role: TokenRole,
}

/// Hard server configuration and resource ceilings.
#[derive(Debug, Clone)]
pub struct ServiceConfig {
    /// Legacy single Bearer token (treated as `default` with [`TokenRole::ReadWrite`]).
    pub auth_token: String,
    /// Optional per-user Bearer token policies (checked alongside `auth_token`).
    pub token_policies: Vec<TokenPolicy>,
    /// Isolated base directory for temporary job artifacts.
    pub work_dir: PathBuf,
    /// Hard maximum request body for synchronous `/compress` and `/decompress`.
    pub max_sync_bytes: usize,
    /// Hard maximum request body for asynchronous `/jobs`.
    pub max_async_bytes: usize,
    /// Hard maximum decompressed output bytes.
    pub max_decompressed_bytes: u64,
    /// Maximum number of active + queued jobs before returning `429`.
    pub max_jobs: usize,
    /// Maximum active + queued jobs per user before returning `429`.
    pub max_jobs_per_user: usize,
    /// Maximum concurrent HTTP connections before returning `503`.
    pub max_connections: usize,
    /// Global in-flight memory budget in bytes for queued/running jobs (`0` = unbounded).
    pub max_memory_bytes: u64,
    /// Retention duration for completed/failed/cancelled job artifacts.
    pub job_ttl: Duration,
    /// Consecutive failed auth attempts per IP before temporary `429` throttling.
    pub max_auth_failures: usize,
    /// Cooldown duration after `max_auth_failures` is reached.
    pub auth_ban_duration: Duration,
    /// Optional JSON-lines file path for security audit events.
    pub audit_log_path: Option<PathBuf>,
    /// Worker limit per compression/decompression operation.
    pub limits: Limits,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            auth_token: String::new(),
            token_policies: Vec::new(),
            work_dir: std::env::temp_dir().join("nxc-service"),
            max_sync_bytes: 8 * 1024 * 1024,
            max_async_bytes: 64 * 1024 * 1024,
            max_decompressed_bytes: 64 * 1024 * 1024,
            max_jobs: 16,
            max_jobs_per_user: 8,
            max_connections: 64,
            max_memory_bytes: 512 * 1024 * 1024,
            job_ttl: Duration::from_secs(900),
            max_auth_failures: 5,
            auth_ban_duration: Duration::from_secs(60),
            audit_log_path: None,
            limits: Limits {
                max_total_output: Some(64 * 1024 * 1024),
                ..Limits::default()
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl JobStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

struct JobRecord {
    owner: String,
    status: JobStatus,
    cancel: CancelToken,
    dir: PathBuf,
    output_path: PathBuf,
    error: Option<String>,
    finished_at: Option<Instant>,
}

#[derive(Default)]
struct Metrics {
    requests_total: AtomicU64,
    rejected_total: AtomicU64,
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
}

struct QueuedJob {
    id: String,
    input_path: PathBuf,
    output_path: PathBuf,
    profile: Profile,
    _mem_guard: MemoryGuard,
}

#[derive(Default)]
struct FairQueue {
    users: VecDeque<String>,
    pending: HashMap<String, VecDeque<QueuedJob>>,
}

impl FairQueue {
    fn push(&mut self, owner: &str, job: QueuedJob) {
        let q = self.pending.entry(owner.to_string()).or_default();
        if q.is_empty() {
            self.users.push_back(owner.to_string());
        }
        q.push_back(job);
    }

    fn pop_next(&mut self) -> Option<QueuedJob> {
        while let Some(owner) = self.users.pop_front() {
            if let Some(q) = self.pending.get_mut(&owner) {
                if let Some(job) = q.pop_front() {
                    if !q.is_empty() {
                        self.users.push_back(owner);
                    } else {
                        self.pending.remove(&owner);
                    }
                    return Some(job);
                }
            }
            self.pending.remove(&owner);
        }
        None
    }
}

/// Shared service state.
pub struct ServiceState {
    config: ServiceConfig,
    jobs: Mutex<HashMap<String, JobRecord>>,
    queue: Mutex<FairQueue>,
    queue_cv: Condvar,
    auth_failures: Mutex<HashMap<IpAddr, (usize, Instant)>>,
    audit_lock: Mutex<()>,
    active_connections: AtomicUsize,
    reserved_memory: AtomicU64,
    metrics: Metrics,
}

impl ServiceState {
    /// Creates a new [`ServiceState`] and ensures `work_dir` exists.
    pub fn new(mut config: ServiceConfig) -> std::io::Result<Arc<Self>> {
        config.limits.max_total_output = Some(config.max_decompressed_bytes);
        fs::create_dir_all(&config.work_dir)?;
        cleanup_stale_tmp(&config.work_dir);
        if let Some(parent) = config.audit_log_path.as_deref().and_then(|p| p.parent()) {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let state = Arc::new(Self {
            config,
            jobs: Mutex::new(HashMap::new()),
            queue: Mutex::new(FairQueue::default()),
            queue_cv: Condvar::new(),
            auth_failures: Mutex::new(HashMap::new()),
            audit_lock: Mutex::new(()),
            active_connections: AtomicUsize::new(0),
            reserved_memory: AtomicU64::new(0),
            metrics: Metrics::default(),
        });
        // Spawn 2 fair-scheduler workers pulling round-robin per user.
        for _ in 0..2 {
            let st = Arc::clone(&state);
            thread::spawn(move || {
                loop {
                    let job = {
                        let mut q = st.queue.lock().unwrap();
                        loop {
                            if let Some(j) = q.pop_next() {
                                break j;
                            }
                            q = st.queue_cv.wait(q).unwrap();
                        }
                    };
                    run_queued_job(&st, job);
                }
            });
        }
        Ok(state)
    }
}

/// Removes stale `*.tmp` files left behind in `work_dir` (and immediate job subdirs) after a crash.
fn cleanup_stale_tmp(dir: &std::path::Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            cleanup_stale_tmp(&p);
        } else if p.extension().and_then(|e| e.to_str()) == Some("tmp") {
            let _ = fs::remove_file(p);
        }
    }
}

struct MemoryGuard {
    state: Arc<ServiceState>,
    bytes: u64,
}

impl Drop for MemoryGuard {
    fn drop(&mut self) {
        if self.bytes > 0 {
            self.state.reserved_memory.fetch_sub(self.bytes, Ordering::Relaxed);
        }
    }
}

/// Binds `addr` and serves HTTP requests until the listener fails.
pub fn serve(addr: &str, state: Arc<ServiceState>) -> std::io::Result<()> {
    let listener = TcpListener::bind(addr)?;
    serve_listener(listener, state)
}

/// Serves HTTP requests on an already-bound [`TcpListener`].
pub fn serve_listener(listener: TcpListener, state: Arc<ServiceState>) -> std::io::Result<()> {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let prev = state.active_connections.fetch_add(1, Ordering::AcqRel);
        if prev >= state.config.max_connections {
            state.active_connections.fetch_sub(1, Ordering::AcqRel);
            state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
            audit_event(&state, "server_busy", "listener", "max_connections");
            let _ = write_json(&mut stream, 503, r#"{"error":"server busy"}"#);
            continue;
        }
        let st = Arc::clone(&state);
        thread::spawn(move || {
            struct ConnGuard(Arc<ServiceState>);
            impl Drop for ConnGuard {
                fn drop(&mut self) {
                    self.0.active_connections.fetch_sub(1, Ordering::AcqRel);
                }
            }
            let _guard = ConnGuard(Arc::clone(&st));
            let _ = handle_connection(stream, &st);
        });
    }
    Ok(())
}

fn handle_connection(mut stream: TcpStream, state: &Arc<ServiceState>) -> std::io::Result<()> {
    const MAX_HEADER_LINE: usize = 8192;
    const MAX_HEADERS: usize = 64;

    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    state.metrics.requests_total.fetch_add(1, Ordering::Relaxed);

    let mut reader = BufReader::new(stream.try_clone()?);
    let Some(req_line) = read_bounded_line(&mut reader, MAX_HEADER_LINE)? else {
        return write_json(&mut stream, 400, r#"{"error":"header line too large"}"#);
    };
    if req_line.is_empty() {
        return Ok(());
    }
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        return write_json(&mut stream, 400, r#"{"error":"bad request"}"#);
    }
    let method = parts[0];
    let target = parts[1];
    let (path, query) = target.split_once('?').unwrap_or((target, ""));

    let mut headers: HashMap<String, String> = HashMap::new();
    for _ in 0..MAX_HEADERS {
        let Some(line) = read_bounded_line(&mut reader, MAX_HEADER_LINE)? else {
            return write_json(&mut stream, 400, r#"{"error":"header line too large"}"#);
        };
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    if method == "GET" && path == "/api/v1/health" {
        return write_json(&mut stream, 200, r#"{"status":"ok"}"#);
    }

    let peer_ip = stream.peer_addr().ok().map(|a| a.ip());
    let peer_label = peer_ip
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "unknown".to_string());

    if is_auth_throttled(state, peer_ip) {
        state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
        audit_event(state, "auth_throttled", &peer_label, path);
        return write_json(
            &mut stream,
            429,
            r#"{"error":"too many failed auth attempts"}"#,
        );
    }

    let Some(principal) = authenticate(&state.config, headers.get("authorization")) else {
        state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
        record_auth_failure(state, peer_ip);
        audit_event(state, "auth_failed", &peer_label, path);
        return write_json(&mut stream, 401, r#"{"error":"unauthorized"}"#);
    };
    clear_auth_failures(state, peer_ip);

    if method == "GET" && path == "/api/v1/metrics" {
        prune_expired_jobs(state);
        let active = state
            .jobs
            .lock()
            .unwrap()
            .values()
            .filter(|j| matches!(j.status, JobStatus::Queued | JobStatus::Running))
            .count();
        let body = format!(
            "{{\"requests_total\":{},\"rejected_total\":{},\"active_jobs\":{},\"bytes_in\":{},\"bytes_out\":{}}}",
            state.metrics.requests_total.load(Ordering::Relaxed),
            state.metrics.rejected_total.load(Ordering::Relaxed),
            active,
            state.metrics.bytes_in.load(Ordering::Relaxed),
            state.metrics.bytes_out.load(Ordering::Relaxed),
        );
        return write_json(&mut stream, 200, &body);
    }

    let content_len: usize = match headers.get("content-length") {
        Some(v) => match v.parse() {
            Ok(n) => n,
            Err(_) => return write_json(&mut stream, 400, r#"{"error":"invalid content-length"}"#),
        },
        None => 0,
    };

    match (method, path) {
        ("POST", "/api/v1/compress") => {
            if principal.role != TokenRole::ReadWrite {
                state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
                audit_event(state, "forbidden", &principal.user_id, path);
                return write_json(&mut stream, 403, r#"{"error":"forbidden"}"#);
            }
            if content_len > state.config.max_sync_bytes {
                state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
                return write_json(&mut stream, 413, r#"{"error":"payload too large"}"#);
            }
            let Some(profile) = parse_profile_query(query) else {
                return write_json(&mut stream, 400, r#"{"error":"invalid profile"}"#);
            };
            let mut input = vec![0u8; content_len];
            if reader.read_exact(&mut input).is_err() {
                return write_json(&mut stream, 400, r#"{"error":"incomplete body"}"#);
            }
            state
                .metrics
                .bytes_in
                .fetch_add(input.len() as u64, Ordering::Relaxed);

            let Ok(engine) = Compressor::with_profile(state.config.limits, profile) else {
                return write_json(&mut stream, 500, r#"{"error":"invalid server config"}"#);
            };
            let mut out = Vec::new();
            match engine.compress_reader(Cursor::new(&input), &mut out, Some(input.len() as u64)) {
                Ok(_) => {
                    state
                        .metrics
                        .bytes_out
                        .fetch_add(out.len() as u64, Ordering::Relaxed);
                    write_bytes(&mut stream, 200, &out)
                }
                Err(err) => write_error(&mut stream, &err),
            }
        }
        ("POST", "/api/v1/decompress") => {
            if content_len > state.config.max_sync_bytes {
                state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
                return write_json(&mut stream, 413, r#"{"error":"payload too large"}"#);
            }
            let mut input = vec![0u8; content_len];
            if reader.read_exact(&mut input).is_err() {
                return write_json(&mut stream, 400, r#"{"error":"incomplete body"}"#);
            }
            state
                .metrics
                .bytes_in
                .fetch_add(input.len() as u64, Ordering::Relaxed);

            let Ok(engine) = Compressor::new(state.config.limits) else {
                return write_json(&mut stream, 500, r#"{"error":"invalid server config"}"#);
            };
            let mut out = Vec::new();
            match engine.decompress_reader(Cursor::new(&input), &mut out) {
                Ok(_) => {
                    state
                        .metrics
                        .bytes_out
                        .fetch_add(out.len() as u64, Ordering::Relaxed);
                    write_bytes(&mut stream, 200, &out)
                }
                Err(err) => write_error(&mut stream, &err),
            }
        }
        ("POST", "/api/v1/jobs") => {
            if principal.role != TokenRole::ReadWrite {
                state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
                audit_event(state, "forbidden", &principal.user_id, path);
                return write_json(&mut stream, 403, r#"{"error":"forbidden"}"#);
            }
            handle_submit_job(
                stream,
                state,
                reader,
                content_len,
                query,
                &principal.user_id,
            )
        }
        ("GET", p) if p.starts_with("/api/v1/jobs/") => {
            let rest = &p["/api/v1/jobs/".len()..];
            if let Some(id) = rest.strip_suffix("/result") {
                handle_job_result(stream, state, id, &principal.user_id)
            } else {
                handle_job_status(stream, state, rest, &principal.user_id)
            }
        }
        ("DELETE", p) if p.starts_with("/api/v1/jobs/") => {
            if principal.role != TokenRole::ReadWrite {
                state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
                audit_event(state, "forbidden", &principal.user_id, path);
                return write_json(&mut stream, 403, r#"{"error":"forbidden"}"#);
            }
            let id = &p["/api/v1/jobs/".len()..];
            handle_job_delete(stream, state, id, &principal.user_id)
        }
        _ => write_json(&mut stream, 404, r#"{"error":"not found"}"#),
    }
}

fn handle_submit_job<R: Read>(
    mut stream: TcpStream,
    state: &Arc<ServiceState>,
    mut reader: R,
    content_len: usize,
    query: &str,
    owner: &str,
) -> std::io::Result<()> {
    if content_len > state.config.max_async_bytes {
        state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
        return write_json(&mut stream, 413, r#"{"error":"payload too large"}"#);
    }
    let Some(profile) = parse_profile_query(query) else {
        return write_json(&mut stream, 400, r#"{"error":"invalid profile"}"#);
    };

    prune_expired_jobs(state);

    {
        let jobs = state.jobs.lock().unwrap();
        let active = jobs
            .values()
            .filter(|j| matches!(j.status, JobStatus::Queued | JobStatus::Running))
            .count();
        let user_active = jobs
            .values()
            .filter(|j| {
                j.owner == owner && matches!(j.status, JobStatus::Queued | JobStatus::Running)
            })
            .count();
        if active >= state.config.max_jobs || user_active >= state.config.max_jobs_per_user {
            state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
            audit_event(state, "quota_exhausted", owner, "/api/v1/jobs");
            return write_json_with_header(
                &mut stream,
                429,
                "Retry-After: 5",
                r#"{"error":"capacity exhausted"}"#,
            );
        }
    }

    let need_mem = content_len as u64;
    if state.config.max_memory_bytes > 0 && need_mem > 0 {
        let mut cur = state.reserved_memory.load(Ordering::Relaxed);
        loop {
            if cur.saturating_add(need_mem) > state.config.max_memory_bytes {
                state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
                audit_event(state, "memory_budget_exhausted", owner, "/api/v1/jobs");
                return write_json_with_header(
                    &mut stream,
                    503,
                    "Retry-After: 5",
                    r#"{"error":"memory budget exhausted"}"#,
                );
            }
            match state.reserved_memory.compare_exchange_weak(
                cur,
                cur + need_mem,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(next) => cur = next,
            }
        }
    }
    let _mem_guard = MemoryGuard {
        state: Arc::clone(state),
        bytes: need_mem,
    };

    let mut input = vec![0u8; content_len];
    if reader.read_exact(&mut input).is_err() {
        return write_json(&mut stream, 400, r#"{"error":"incomplete body"}"#);
    }
    state
        .metrics
        .bytes_in
        .fetch_add(input.len() as u64, Ordering::Relaxed);

    let id = generate_job_id()?;
    let job_dir = state.config.work_dir.join(&id);
    fs::create_dir_all(&job_dir)?;
    let input_path = job_dir.join("input.bin");
    let output_path = job_dir.join("output.nxc");
    fs::write(&input_path, &input)?;

    let cancel = CancelToken::new();
    {
        let mut jobs = state.jobs.lock().unwrap();
        jobs.insert(
            id.clone(),
            JobRecord {
                owner: owner.to_string(),
                status: JobStatus::Queued,
                cancel: cancel.clone(),
                dir: job_dir,
                output_path: output_path.clone(),
                error: None,
                finished_at: None,
            },
        );
    }

    {
        let mut q = state.queue.lock().unwrap();
        q.push(
            owner,
            QueuedJob {
                id: id.clone(),
                input_path,
                output_path,
                profile,
                _mem_guard,
            },
        );
    }
    state.queue_cv.notify_one();

    let body = format!(r#"{{"id":"{id}","state":"queued"}}"#);
    write_json(&mut stream, 202, &body)
}

fn run_queued_job(st: &Arc<ServiceState>, job: QueuedJob) {
    let QueuedJob {
        id: job_id,
        input_path,
        output_path,
        profile,
        _mem_guard,
    } = job;
    let (cancel, input_len) = {
        let mut jobs = st.jobs.lock().unwrap();
        let Some(j) = jobs.get_mut(&job_id) else {
            return;
        };
        if j.status == JobStatus::Cancelled {
            return;
        }
        j.status = JobStatus::Running;
        let len = fs::metadata(&input_path).ok().map(|m| m.len());
        (j.cancel.clone(), len)
    };

    let res = (|| -> nexacompress::Result<u64> {
        let engine = Compressor::with_profile(st.config.limits, profile)?;
        let src = File::open(&input_path)?;
        let dst = File::create(&output_path)?;
        let stats = engine.compress_reader_with_cancel(src, dst, input_len, Some(&cancel))?;
        Ok(stats.total_stream_bytes)
    })();
    let _ = fs::remove_file(&input_path);

    let mut jobs = st.jobs.lock().unwrap();
    if let Some(j) = jobs.get_mut(&job_id) {
        if j.status == JobStatus::Cancelled {
            let _ = fs::remove_dir_all(&j.dir);
            return;
        }
        match res {
            Ok(out_bytes) => {
                st.metrics.bytes_out.fetch_add(out_bytes, Ordering::Relaxed);
                j.status = JobStatus::Completed;
                j.finished_at = Some(Instant::now());
            }
            Err(Error::Cancelled) => {
                j.status = JobStatus::Cancelled;
                j.finished_at = Some(Instant::now());
                let _ = fs::remove_dir_all(&j.dir);
            }
            Err(err) => {
                j.status = JobStatus::Failed;
                j.error = Some(err.to_string());
                j.finished_at = Some(Instant::now());
                let _ = fs::remove_file(&j.output_path);
            }
        }
    }
}

fn handle_job_status(
    mut stream: TcpStream,
    state: &Arc<ServiceState>,
    id: &str,
    owner: &str,
) -> std::io::Result<()> {
    let jobs = state.jobs.lock().unwrap();
    let Some(job) = jobs.get(id) else {
        return write_json(&mut stream, 404, r#"{"error":"job not found"}"#);
    };
    if job.owner != owner {
        state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
        audit_event(state, "forbidden_job", owner, id);
        return write_json(&mut stream, 403, r#"{"error":"forbidden"}"#);
    }
    let err_json = job
        .error
        .as_ref()
        .map(|e| format!(r#","error":"{}""#, e.replace('"', "'")))
        .unwrap_or_default();
    let body = format!(
        r#"{{"id":"{id}","state":"{}"{err_json}}}"#,
        job.status.as_str()
    );
    write_json(&mut stream, 200, &body)
}

fn handle_job_result(
    mut stream: TcpStream,
    state: &Arc<ServiceState>,
    id: &str,
    owner: &str,
) -> std::io::Result<()> {
    let path = {
        let jobs = state.jobs.lock().unwrap();
        let Some(job) = jobs.get(id) else {
            return write_json(&mut stream, 404, r#"{"error":"job not found"}"#);
        };
        if job.owner != owner {
            state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
            audit_event(state, "forbidden_job", owner, id);
            return write_json(&mut stream, 403, r#"{"error":"forbidden"}"#);
        }
        if job.status != JobStatus::Completed {
            return write_json(&mut stream, 409, r#"{"error":"job not completed"}"#);
        }
        job.output_path.clone()
    };
    let bytes = fs::read(path)?;
    write_bytes(&mut stream, 200, &bytes)
}

fn handle_job_delete(
    mut stream: TcpStream,
    state: &Arc<ServiceState>,
    id: &str,
    owner: &str,
) -> std::io::Result<()> {
    let mut jobs = state.jobs.lock().unwrap();
    let Some(existing) = jobs.get(id) else {
        return write_json(&mut stream, 404, r#"{"error":"job not found"}"#);
    };
    if existing.owner != owner {
        state.metrics.rejected_total.fetch_add(1, Ordering::Relaxed);
        audit_event(state, "forbidden_job", owner, id);
        return write_json(&mut stream, 403, r#"{"error":"forbidden"}"#);
    }
    let mut job = jobs.remove(id).unwrap();
    job.cancel.cancel();
    job.status = JobStatus::Cancelled;
    let _ = fs::remove_dir_all(&job.dir);
    write_json(&mut stream, 200, r#"{"state":"cancelled"}"#)
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_len: usize,
) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            break;
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            if buf.len() + pos + 1 > max_len {
                return Ok(None);
            }
            buf.extend_from_slice(&avail[..=pos]);
            reader.consume(pos + 1);
            break;
        }
        if buf.len() + avail.len() > max_len {
            return Ok(None);
        }
        let n = avail.len();
        buf.extend_from_slice(avail);
        reader.consume(n);
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn prune_expired_jobs(state: &Arc<ServiceState>) {
    let now = Instant::now();
    let ttl = state.config.job_ttl;
    let mut jobs = state.jobs.lock().unwrap();
    jobs.retain(|_, job| {
        let expired = job
            .finished_at
            .map(|t| now.duration_since(t) >= ttl)
            .unwrap_or(false);
        if expired {
            let _ = fs::remove_dir_all(&job.dir);
            false
        } else {
            true
        }
    });
}

struct AuthPrincipal {
    user_id: String,
    role: TokenRole,
}

fn authenticate(config: &ServiceConfig, header: Option<&String>) -> Option<AuthPrincipal> {
    let given = header?.strip_prefix("Bearer ")?;
    for policy in &config.token_policies {
        if !policy.token.is_empty() && constant_time_eq(policy.token.as_bytes(), given.as_bytes()) {
            return Some(AuthPrincipal {
                user_id: policy.user_id.clone(),
                role: policy.role,
            });
        }
    }
    if !config.auth_token.is_empty()
        && constant_time_eq(config.auth_token.as_bytes(), given.as_bytes())
    {
        return Some(AuthPrincipal {
            user_id: "default".to_string(),
            role: TokenRole::ReadWrite,
        });
    }
    None
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_auth_throttled(state: &ServiceState, peer_ip: Option<IpAddr>) -> bool {
    let Some(ip) = peer_ip else { return false };
    if state.config.max_auth_failures == 0 {
        return false;
    }
    let now = Instant::now();
    let mut map = state.auth_failures.lock().unwrap();
    match map.get(&ip) {
        Some(&(count, until)) if count >= state.config.max_auth_failures && now < until => true,
        Some(&(count, until)) if count >= state.config.max_auth_failures && now >= until => {
            map.remove(&ip);
            false
        }
        _ => false,
    }
}

fn record_auth_failure(state: &ServiceState, peer_ip: Option<IpAddr>) {
    let Some(ip) = peer_ip else { return };
    if state.config.max_auth_failures == 0 {
        return;
    }
    let until = Instant::now() + state.config.auth_ban_duration;
    let mut map = state.auth_failures.lock().unwrap();
    let entry = map.entry(ip).or_insert((0, until));
    entry.0 = entry.0.saturating_add(1);
    entry.1 = until;
}

fn clear_auth_failures(state: &ServiceState, peer_ip: Option<IpAddr>) {
    if let Some(ip) = peer_ip {
        state.auth_failures.lock().unwrap().remove(&ip);
    }
}

fn audit_event(state: &ServiceState, event: &str, peer: &str, detail: &str) {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let line = format!(
        "{{\"ts_epoch_ms\":{ts_ms},\"event\":\"{event}\",\"peer\":\"{}\",\"detail\":\"{}\"}}\n",
        peer.replace('"', ""),
        detail.replace('"', "")
    );
    if let Some(path) = &state.config.audit_log_path {
        let _guard = state.audit_lock.lock().unwrap();
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

fn parse_profile_query(query: &str) -> Option<Profile> {
    if query.is_empty() {
        return Some(Profile::Balanced);
    }
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "profile" {
                return match v {
                    "fast" => Some(Profile::Fast),
                    "balanced" => Some(Profile::Balanced),
                    "max" => Some(Profile::Max),
                    _ => None,
                };
            }
        }
    }
    Some(Profile::Balanced)
}

fn generate_job_id() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn write_error(stream: &mut TcpStream, err: &Error) -> std::io::Result<()> {
    let code = match err {
        Error::LimitExceeded(_) => 413,
        Error::InvalidMagic
        | Error::UnsupportedVersion { .. }
        | Error::MalformedFormat(_)
        | Error::UnsupportedFeature(_)
        | Error::Truncated
        | Error::ChecksumMismatch(_)
        | Error::InvalidCodecStream(_) => 400,
        _ => 500,
    };
    let body = format!(r#"{{"error":"{}"}}"#, err.to_string().replace('"', "'"));
    write_json(stream, code, &body)
}

fn write_json(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    write_response(stream, status, "application/json", None, body.as_bytes())
}

fn write_json_with_header(
    stream: &mut TcpStream,
    status: u16,
    extra_header: &str,
    body: &str,
) -> std::io::Result<()> {
    write_response(
        stream,
        status,
        "application/json",
        Some(extra_header),
        body.as_bytes(),
    )
}

fn write_bytes(stream: &mut TcpStream, status: u16, body: &[u8]) -> std::io::Result<()> {
    write_response(stream, status, "application/octet-stream", None, body)
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    extra_header: Option<&str>,
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        _ => "Internal Server Error",
    };
    let extra = extra_header.map(|h| format!("{h}\r\n")).unwrap_or_default();
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_cleans_stale_tmp_and_memory_guard_releases() {
        let dir = std::env::temp_dir().join("nxc-service-test-092");
        let sub = dir.join("job123");
        let _ = fs::create_dir_all(&sub);
        let stale = sub.join("output.tmp");
        fs::write(&stale, b"partial").unwrap();

        let state = ServiceState::new(ServiceConfig {
            work_dir: dir.clone(),
            max_memory_bytes: 1024,
            ..ServiceConfig::default()
        })
        .unwrap();
        assert!(!stale.exists(), "stale .tmp should be removed on startup");

        state.reserved_memory.store(1024, Ordering::Relaxed);
        {
            let _g = MemoryGuard {
                state: Arc::clone(&state),
                bytes: 512,
            };
            assert_eq!(state.reserved_memory.load(Ordering::Relaxed), 1024);
        }
        assert_eq!(state.reserved_memory.load(Ordering::Relaxed), 512);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fair_queue_alternates_between_users() {
        let state = ServiceState::new(ServiceConfig {
            work_dir: std::env::temp_dir().join("nxc-service-fair-test"),
            ..ServiceConfig::default()
        })
        .unwrap();
        let mk = |id: &str| QueuedJob {
            id: id.to_string(),
            input_path: PathBuf::new(),
            output_path: PathBuf::new(),
            profile: Profile::Balanced,
            _mem_guard: MemoryGuard {
                state: Arc::clone(&state),
                bytes: 0,
            },
        };
        let mut q = FairQueue::default();
        q.push("alice", mk("a1"));
        q.push("alice", mk("a2"));
        q.push("alice", mk("a3"));
        q.push("bob", mk("b1"));
        let order: Vec<String> = std::iter::from_fn(|| q.pop_next().map(|j| j.id)).collect();
        assert_eq!(order, vec!["a1", "b1", "a2", "a3"]);
    }
}
