# NexaCompress — Integration Design

| | |
|---|---|
| **Status** | Draft (architecture decision recorded) |
| **Decision** | Rust library **and** standalone HTTP service |
| **Core rule** | One engine; several integration surfaces |

## 1. Goals

- In-process use by Rust applications through the `nexacompress` crate.
- Language-neutral and remote use through an HTTP service.
- Identical codec, container, and integrity behavior on every path.
- Library use without any service installed or reachable.
- Service concerns (identity, quotas, job state, transport) kept out of
  codec and format code.

## 2. Logical architecture

```text
Rust application / nxc CLI              Remote application
          |                                     |
     nexacompress                         HTTPS API
          |                                     |
          |                               nxc-service
          |                                     |
          +----------- nexacompress ------------+
                            |
           Pipeline / selector / resource limits
                            |
             nxc-codec  +  nxc-format  +  nxc-core
```

`nxc-service` depends on `nexacompress` and must not reimplement NXC-LZ,
selection, container serialization, or checksums.

## 3. Rust library contract

Builder-based configuration, explicit operations, no hidden global state.
Names below are provisional:

```rust
let engine = Compressor::builder()
    .profile(Profile::Balanced)
    .resource_policy(ResourcePolicy::Low)
    .memory_limit(64 * 1024 * 1024)
    .max_workers(2)
    .build()?;

engine.compress_file("backup.sql", "backup.sql.nxc")?;
```

This illustrates intended ergonomics, not an implemented API.

Required capabilities:

| Capability | Notes |
|---|---|
| Compress / decompress files | Writes to a temporary file, renames only after success |
| Compress / decompress `Read` → `Write` | Streaming, bounded buffers |
| Compress / decompress byte slices | Convenience for small data, with size limits |
| Inspect | Header, metadata, chunk statistics, without decoding payloads |
| Test | Full decode and integrity check, output discarded |
| Progress | Callback or channel with bytes processed |
| Cancellation | Cooperative token checked between chunks and inside long loops |
| Structured errors | Error categories from `ARCHITECTURE.md` §8 |

Each engine instance owns its limits and worker pool. There is no hidden
global thread pool.

## 4. HTTP service contract

### 4.1 Endpoints (v1)

| Method | Endpoint | Purpose |
|---|---|---|
| `POST` | `/api/v1/compress` | Small synchronous compression (streamed body) |
| `POST` | `/api/v1/decompress` | Small synchronous decompression (streamed body) |
| `POST` | `/api/v1/jobs` | Submit an asynchronous job |
| `GET` | `/api/v1/jobs/{id}` | Job state and progress |
| `GET` | `/api/v1/jobs/{id}/result` | Download the result of a completed job |
| `DELETE` | `/api/v1/jobs/{id}` | Cancel a job and delete its data |
| `GET` | `/api/v1/health` | Liveness and readiness |
| `GET` | `/api/v1/metrics` | Operational metrics; authenticated |

Bodies are streamed as `application/octet-stream`; large files are never
sent as base64 JSON. Job states: `queued`, `running`, `completed`,
`failed`, `cancelled`. Completed results expire after a configured
retention period and are then deleted.

### 4.2 Request policy

A request may choose a profile and resource policy, but server-side hard
ceilings always win. Before starting expensive work, the service
validates authorization, declared and actual input size, output limits,
and supported format versions. Client-supplied filesystem paths are
never accepted.

### 4.3 Security requirements

- TLS for any network exposure (directly or via a reverse proxy).
- Authentication on every endpoint except `health`; per-tenant authorization for jobs.
- Per-tenant quotas, rate limits, and concurrency limits.
- Randomized, isolated work directories with restrictive permissions.
- Limits on request size, decompressed output, job duration, and temporary storage.
- No payload contents or sensitive filenames in logs or metrics.
- Job IDs are unguessable (at least 128 random bits).

See `SECURITY_MODEL.md` for the threat model.

## 5. Shared behavior and compatibility

The library and service share golden test vectors and the same reader and
writer. The service reports engine version, format version, job result,
and structured error category. HTTP API versioning is independent of NXC
format versioning, and an API upgrade never changes the meaning of an
existing NXC file.

## 6. Deployment

| Target | Form |
|---|---|
| Linux | Native binary and systemd unit; cgroup v2 limits respected |
| Docker | Official image on a minimal Linux base, non-root user, read-only root filesystem, data directory as a volume |
| Windows | Native binary for library, CLI, and service; Windows service wrapper evaluated later |

The service keeps compression semantics stateless. Job state and
temporary artifacts have a controlled lifecycle with idempotent cleanup.
Reverse-proxy deployment is supported but not required.

## 7. Acceptance gates

- The same input and configuration produce valid output through library, CLI, and service.
- Each path decodes the others' output.
- The library works with the service stopped or absent.
- The service enforces authentication, quotas, and hard resource limits.
- Cancellation, client disconnect, and process crash are tested.
- No production claim until security, compatibility, and load tests pass.
