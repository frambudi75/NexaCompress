# NexaCompress — Security Model

| | |
|---|---|
| **Status** | Implemented (`0.9.0` core safety; sealed mode planned after `1.0.0`) |
| **Scope** | Data integrity, safe decoding, service security, and the planned sealed (encrypted) mode |

## 1. Security goals

| Goal | Provided by | Status |
|---|---|---|
| **No data loss**: output decodes to exactly the input | Lossless codecs, round-trip and property tests, BLAKE3 content digest | Core requirement |
| **Corruption is detected**, never silently accepted | CRC32C per header, metadata, and chunk; mandatory END record | Core requirement |
| **Safe decoding** of hostile files | Strict validation, limits, checked arithmetic, fuzzing | Core requirement |
| **Host protection** from decompression bombs and resource exhaustion | Hard limits on chunk size, output, memory, time | Core requirement |
| **Source protection**: failures never damage input files | Write-to-temp-then-rename, read-only source access | Core requirement |
| **Confidentiality and authenticity** of compressed data | Sealed mode (§6) | Planned after 1.0 |

## 2. Threat model

| Threat | Example | Mitigation |
|---|---|---|
| Malformed or hostile `.nxc` file | Huge declared lengths, invalid LZ distances, endless records | Validation order in `FORMAT_SPEC.md` §10, limits, fuzzing |
| Decompression bomb | Small file declaring terabytes of output | Per-chunk ceiling (64 MiB), total output limit enforced while writing |
| Accidental corruption | Disk bit flip, truncated download | CRC32C per record, mandatory END and trailer, optional BLAKE3 digest |
| Encoder or decoder bug | Wrong bytes after round trip | BLAKE3 digest of content, differential and property tests, golden files |
| Path attacks via metadata | `../../etc/passwd` as original name | Base names only; extraction never uses stored names as paths without sanitizing |
| Service abuse | Floods of jobs, huge uploads | Authentication, quotas, rate limits, admission control |
| Cross-tenant data leak | Guessable job IDs, shared temp dirs | 128-bit random IDs, isolated per-job directories, authorization on every job |
| Sensitive data in logs | File contents or names in logs | Payloads never logged; names redacted by default |
| Supply-chain compromise | Malicious dependency | Minimal dependencies, `cargo-deny`, `cargo-audit`, pinned lockfile |
| Deliberate tampering | Attacker edits file and recomputes CRC | **Not covered** without sealed mode; CRC32C and BLAKE3 are not authentication |

## 3. Decoder safety rules

- Every length, count, offset, and identifier is validated before use.
- Every value is checked against configured limits **before** memory is allocated.
- All arithmetic on untrusted values uses checked operations.
- Chunk CRC is verified before any codec sees the payload.
- No recursion on untrusted structure; no unbounded loops.
- Unknown mandatory features are rejected; unknown optional features are skipped by declared length.
- Malformed input returns an error; it never panics, aborts, or hangs.

## 4. Code safety policy

- `#![forbid(unsafe_code)]` in `nxc-core`, `nxc-format`, and `nxc-codec`
  until a benchmark proves a specific `unsafe` block is necessary.
- Any later `unsafe` block requires a written safety comment, a dedicated
  test, fuzz coverage, and review. Miri runs on the affected crate in CI.
- `clippy` with `-D warnings`, `rustfmt`, and `cargo-deny` gate every merge.
- Fuzz targets (`cargo-fuzz`) exist for the reader and every decoder from
  the phase in which each is introduced.

## 5. Integrity checks

| Check | Covers | Cost |
|---|---|---|
| CRC32C (hardware-accelerated where available) | Header, metadata, every record | Very low |
| BLAKE3-256 content digest | Entire uncompressed content | Low; on by default, can be disabled for `fast` |
| END record | Chunk count, total size, presence | Negligible |

`nxc test file.nxc` performs a full decode and verifies every check
without writing output. File-based library and CLI operations use
`write_atomic` (write to a unique `.tmp` file in the destination
directory, flush, and rename only on success; remove `.tmp` on any
error). `nxc-service` bounds header lines to `8 KiB`, caps concurrent
connections (`503`), and expires finished job artifacts via `job_ttl`.

## 6. Sealed mode (planned, after 1.0)

Sealed mode adds confidentiality and authenticity as a separately
specified layer, enabled by a new mandatory header flag so that older
readers reject sealed files instead of misreading them.

Design direction, to be finalized by security review:

- **Compress, then encrypt** each chunk payload with an AEAD cipher
  (candidates: XChaCha20-Poly1305, AES-256-GCM).
- **Associated data** binds the stream header, chunk sequence number, and
  a final-chunk marker, so chunks cannot be reordered, dropped, or
  truncated without detection.
- **Keys:** raw 256-bit keys, passwords through Argon2id with a random
  per-stream salt, and later public-key recipients (X25519).
- **Metadata** is encrypted too, since file names can be sensitive.
- **Implementation** uses audited crates (RustCrypto family); no custom
  cryptographic primitives.

Known limitation: compressed size can leak information about content
(the CRIME and BREACH class of attacks) when an attacker can mix chosen
data with secrets in the same input. Sealed mode will document this and
offer a fixed-chunk padding option for sensitive use.

Until sealed mode exists, users who need confidentiality should encrypt
NXC files with an established tool (for example `age`) after compression.

## 7. Future archive mode

A multi-file archive mode is out of scope for the MVP. If added, it must
defend against path traversal, absolute paths, symlink and hard-link
attacks, device files, and overwriting existing files.

## 8. Vulnerability reporting

A `SECURITY.md` with a private reporting channel and a disclosure policy
is published before the first public release.

## 9. NexaGuard Security Layer (`NG-01` to `NG-16`)

NexaGuard is the cross-component security baseline spanning `nxc-core`, `nxc-format`, `nxc-codec`, `nexacompress`, `nxc-cli`, `nxc-service`, and `nxc-gui` (see `RESPONSIBLE_USE_POLICY.md`).

| ID | Rule | Current Implementation Status (`0.9.0`) |
|---|---|---|
| `NG-01` | Source Protection | Implemented: source files are opened read-only and never deleted |
| `NG-02` | No Silent Encryption | Implemented: no encryption exists; sealed mode is deferred after `1.0.0` |
| `NG-03` | Safe Output | Implemented: `write_atomic` (`.tmp` + rename); CLI blocks overwriting existing outputs unless `--force` is passed |
| `NG-04` | Path Restriction | Implemented: archive extraction blocks `..`, `:`, `/`, symlinks (`sanitize_rel_path`); CLI enforces `--allow-dir <DIR>` boundaries |
| `NG-05` | Explicit Authorization | Implemented: `nxc-service` enforces Bearer auth + `ReadOnly`/`ReadWrite` roles (`403`); CLI requires `--force` to overwrite existing outputs |
| `NG-06` | Integrity Verification | Implemented: CRC32C per record, mandatory `END` record, optional BLAKE3 digest, `nxc test` |
| `NG-07` | Resource Limits | Implemented: `Limits` (`max_chunk_size`, `max_total_output`, `memory_budget`, `max_workers`), checked arithmetic |
| `NG-08` | Abuse Detection | Implemented (`nxc-service`): `429` job quota, `503` connection cap, and per-IP `max_auth_failures` cooldown (`429`) |
| `NG-09` | Audit Trail | Implemented (`nxc-service`): JSONL security audit log via `NXC_AUDIT_LOG` (records rejections/throttling without tokens or payloads) |
| `NG-10` | Safe Decoder | Implemented: bounds checked before allocation, `#![forbid(unsafe_code)]` in core/format/codec |
| `NG-11` | Failure Recovery | Implemented: `.tmp` files are removed on error/cancel; source files stay untouched |
| `NG-12` | Secure Service | Implemented: per-user Bearer RBAC (`constant_time_eq`), cross-user job isolation (`403`), per-user & global job quotas (`429`), auth throttling, `max_sync_bytes`/`max_async_bytes`, `job_ttl`, isolated `work_dir` (TLS via reverse proxy) |
| `NG-13` | Resource Exhaustion Protection | Partial: global atomic memory budget (`NXC_MAX_MEMORY_MB` / `503`), per-user job quota; fair multi-user job scheduling planned for `0.9.2` |
| `NG-14` | Job Isolation | Implemented: per-job isolated `work_dir` subdirectory + cross-user `403` enforcement |
| `NG-15` | Secure Temporary Storage | Implemented: `write_atomic` (`.tmp` + flush + rename) + automatic startup `*.tmp` cleanup in `work_dir` |
| `NG-16` | Dependency Security | Planned: automated `cargo audit` & reproducible dependency check before `1.0.0` |

