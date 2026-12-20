# NexaCompress — Development Roadmap

| | |
|---|---|
| **Status** | Release Candidate (`0.9.0` — P0–P7 implemented; P8 `1.0.0` pending fuzzing & external benchmarks) |
| **Direction** | Universal, lossless, resource-bounded compression |
| **Implementation** | Rust workspace, Apache-2.0 |
| **Platforms** | Linux (primary), Windows, Docker |
| **First deliverable** | Library and CLI with a native codec and the NXC container |

## 1. Principles

- Correctness before optimization.
- Every phase is testable and ends in a usable release.
- Benchmark against mature tools from the first real codec onward.
- No promise of universal size reduction.
- The format is not frozen until golden files and compatibility tests exist.
- The decoder stays bounded, defensive, and simpler than the encoder.
- Progress is judged by acceptance criteria, not by dates.

## 2. Phase overview

```mermaid
flowchart LR
    P0["P0 Foundation"] --> P1["P1 Format + RAW (0.1.0)"]
    P1 --> P2["P2 RLE + NXC-LZ (0.2.0)"]
    P2 --> P3["P3 Huffman + adaptive (0.3.0)"]
    P3 --> P4["P4 Streaming + resources (0.4.0)"]
    P4 --> P5["P5 Tuning + benchmarks (0.5.0)"]
    P5 --> P6["P6 Service + Docker (0.6.0)"]
    P6 --> P7["P7 Hardening (0.9.0)"]
    P7 --> P8["P8 Stable (1.0.0)"]
```

## 3. Phases

### P0 — Foundation

**Scope**

- Cargo workspace with `nxc-core`, `nxc-format`, `nxc-codec`, `nexacompress`, `nxc-cli`.
- Apache-2.0 `LICENSE` and `NOTICE`; dependency license policy enforced by `cargo-deny`.
- CI on Linux and Windows: `rustfmt`, `clippy -D warnings`, tests, `cargo-deny`.
- Error model, limit types, codec and transform traits in `nxc-core`.
- Decide MSRV.

**Acceptance**

- Workspace builds and tests pass on Linux and Windows in CI.
- Design documents are consistent with each other.
- Open decisions are tracked in `ARCHITECTURE.md` §12.
- No unsupported performance claims in any document.

### P1 — Format, RAW, library and CLI skeleton → `0.1.0`

**Scope**

- NXC writer and reader per `FORMAT_SPEC.md`: header, metadata, CHUNK, END, trailer.
- CRC32C on every record; BLAKE3 content digest.
- RAW codec.
- `nexacompress` public API skeleton (files, `Read`/`Write`, slices, inspect, test).
- `nxc compress | decompress | info | test`, built on the library.
- Write-to-temp-then-rename for file output.

**Acceptance**

- Byte-exact round trip for empty, tiny, and multi-chunk inputs.
- Truncation at any byte, including at chunk boundaries, is detected.
- Header, record, and digest corruption are detected.
- No allocation driven by an unvalidated declared size.
- First fuzz target for the reader.

### P2 — RLE and NXC-LZ → `0.2.0`

**Scope**

- Byte-exact wire specs for RLE and NXC-LZ in `ALGORITHM.md` §8, with test vectors.
- RLE codec; NXC-LZ encoder (hash matcher) and strict decoder.
- RAW fallback when payload is not strictly smaller.
- Fuzz targets for both decoders.
- First comparison against Zstandard, LZ4, gzip on the benchmark matrix.

**Acceptance**

- Property tests pass over random and adversarial inputs.
- Decoder rejects invalid distances, lengths, truncated payloads, and output overruns.
- First benchmark report published, including losing datasets.

### P3 — Entropy coding and adaptive selection → `0.3.0`

**Scope**

- Canonical Huffman; codecs NXC-LZ + Huffman and Huffman-only.
- Bounded analyzer and candidate selector.
- Profiles `fast`, `balanced`, `max`.

**Acceptance**

- Selection is deterministic for fixed input and configuration.
- Candidate evaluation stays within its documented budget.
- Every chunk records its exact codec and transform.
- `balanced` has documented CPU and memory bounds.

### P4 — Streaming and resource-aware pipeline → `0.4.0`

**Scope**

- Bounded input queue, worker pool, reorder buffer, and backpressure.
- Memory accounting and the worst-case budget check (`RESOURCE_AWARE_ARCHITECTURE.md` §3.1).
- Resource policies `low`, `normal`, `high`, using effective cgroup and affinity limits.
- Parallel compression and decompression across chunks.
- Cancellation, progress reporting, and cleanup on failure.
- Optional INDEX record and seekable partial extraction.

**Acceptance**

- Large files process without whole-file buffering.
- Peak accounted memory stays within the configured budget in stress tests.
- Output is identical regardless of worker count.
- Cancellation and failure never damage the source or leave a "valid" partial file.

### P5 — Transforms, rANS, tuning, benchmark suite → `0.5.0`

**Scope**

- Delta, byte shuffle, bit shuffle transforms.
- rANS codec and evaluation against Huffman.
- Match-search tuning (lazy matching, chain depth) per profile.
- `nxc-bench` reproducible harness; `nxc benchmark` command.
- Decide default chunk size and entropy stage from data.

**Acceptance**

- Full benchmark report against Zstandard, LZ4, Brotli, gzip, xz with environment and variance.
- Defaults are justified by published measurements.

### P6 — Standalone service and Docker → `0.6.0`

**Scope**

- `nxc-service` HTTP API per `INTEGRATION_DESIGN.md` §4.
- Authentication, authorization, quotas, rate limits, admission control.
- Isolated temporary storage with retention and idempotent cleanup.
- Official Docker image (non-root, read-only root filesystem); CI Docker build.

**Acceptance**

- Service and library pass the same golden and round-trip tests.
- Invalid, oversized, and unauthorized requests are rejected safely.
- Library remains fully usable with the service absent.

### P7 — Hardening and format candidate → `0.9.0`

**Scope**

- Extended fuzzing campaign over reader and all decoders.
- Corruption, mutation, and resource-exhaustion tests.
- Stress tests from the validation matrix on Linux, Windows, and Docker.
- Golden files for every codec, transform, and flag combination.
- Dependency and license review; `SECURITY.md` published.

**Acceptance**

- No known crash, hang, or memory-safety issue in the fuzzing campaign.
- All limits hold under stress.
- Golden files decode identically on every supported platform.
- Format specification matches the implementation exactly.

### P8 — Stable release → `1.0.0` (Pending)

**Remaining gates before `1.0.0`:**

- Run `cargo-fuzz` campaign (`decode_stream`, `decode_codecs`) on Linux nightly.
- Publish reproducible benchmark report comparing against `zstd`, `lz4`, `brotli`, `gzip`, and `xz`.
- Freeze NXC as `format_major = 1` (remove provisional notice in `FORMAT_SPEC.md`).
- Stabilize Rust public API and tag `v1.0.0` release binaries.

### After 1.0

- Sealed mode (authenticated encryption), see `SECURITY_MODEL.md` §6.
- C ABI and Python bindings.
- Solid (cross-chunk) mode, if benchmarks justify it.
- Context modeling inside the `max` profile.
- Multi-file archive mode.

## 4. Benchmark matrix

Datasets: SQL dumps, JSON, XML, CSV, plain text and logs, source code,
executables, JPEG, PNG, MP4, ZIP and gzip archives, random and
encrypted-like data, and very large streamed inputs.

Record: input and output bytes including container overhead, compression
and decompression throughput, peak RSS, CPU time, dataset BLAKE3 hash,
hardware and software environment, repetitions, and variance.

## 5. Release gates

| Release | Required capability |
|---|---|
| `0.1.0` | NXC container, RAW, library and CLI skeleton |
| `0.2.0` | RLE and NXC-LZ with strict decoders |
| `0.3.0` | Huffman, adaptive selection, profiles |
| `0.4.0` | Streaming, bounded parallel pipeline, resource policies |
| `0.5.0` | Transforms, rANS, tuned defaults, benchmark suite |
| `0.6.0` | HTTP service and Docker image |
| `0.9.0` | Hardening complete, format candidate |
| `0.9.1` | Service RBAC, GUI media hint, `SHA256SUMS.txt` |
| `0.9.2` | Concurrency & resource hardening (`NXC_MAX_MEMORY_MB`, startup `.tmp` cleanup, fair scheduling) |
| `0.9.3` | Decoder security & NXC compatibility test suite |
| `0.9.4` | Crash recovery & storage safety |
| `0.9.5` | Stress test matrix (1–10 GB, 20 concurrent, low RAM) & external benchmarks |
| `0.9.6` | Security review, `cargo audit`, & Release Candidate |
| `1.0.0` | Frozen format, stable API, CLI, service, binaries |

Versions are milestones, not calendar commitments.

## 6. CLI scope

```bash
nxc compress input.bin -o output.nxc
nxc decompress output.nxc -o restored.bin
nxc info output.nxc
nxc test output.nxc
nxc benchmark input.bin
```

Options added over time: `--profile`, `--policy`, `--chunk-size`,
`--workers`, `--memory-limit`, `--max-output`. Every option maps to a
documented library setting. The service exposes the same settings, but
never lets callers exceed server-side hard limits.

## 7. Risks and mitigations

| Risk | Mitigation |
|---|---|
| Ratio below mature codecs | Benchmark from P2; focus on measured strengths; publish honestly |
| High CPU from adaptive analysis | Bounded sampling and candidate count per profile |
| Excessive RAM | Streaming, bounded queues, worst-case budget check |
| Format incompatibility | Versioning, golden files, freeze gate |
| Decoder vulnerabilities | Fuzzing, checked arithmetic, no `unsafe`, limits |
| Platform differences (Linux vs Windows) | CI on both from P0; golden files on every platform |
| Scope creep | GUI, encryption, archive mode, context modeling stay out of the MVP |
| Misleading benchmarks | Publish full datasets, settings, and losses |

## 8. Definition of success

NexaCompress succeeds when it delivers byte-exact round trips, a
documented and versioned container, safe bounded decoding, practical
streaming, a balanced adaptive mode, reproducible benchmark evidence, and
a maintainable library, CLI, and service.

Beating every established compressor is not a release requirement. The
project shows where it performs well and reports honestly where it does
not.
