# NexaCompress — Architecture

| | |
|---|---|
| **Status** | Release Candidate (`0.9.0`) |
| **Purpose** | Universal, lossless, adaptive compression engine |
| **Language** | Rust (stable toolchain) |
| **License** | Apache License 2.0 |
| **Platforms** | Linux (primary), Windows, Docker (Linux images) |

## 1. Product vision

NexaCompress is a native, lossless compression engine with its own
container format (NXC) and its own codecs. It targets four goals at once:

1. **Small output.** Never lose a byte; aim for the smallest output the
   active profile can afford.
2. **Light on the host.** CPU, RAM, and I/O use are bounded by explicit,
   enforced limits.
3. **Safe.** Hostile input cannot crash the decoder or exhaust memory, and
   corruption is always detected.
4. **Embeddable.** Usable as a Rust library, a CLI, and an HTTP service,
   all backed by one engine.

Existing codecs (Zstandard, LZ4, Brotli, gzip, xz) are used as benchmark
baselines. The core is not a wrapper around them.

### 1.1 Honest trade-offs

Smallest output and lowest CPU use pull in opposite directions: finding
more redundancy costs more computation. NexaCompress does not hide this
trade-off; it exposes it through profiles (§7) and guarantees that every
profile stays inside hard resource limits.

What the project does promise:

- Byte-exact round trips, always.
- Output is never meaningfully larger than input: incompressible chunks are
  stored RAW (28 bytes overhead per chunk plus a fixed header and END).
- Resource use never exceeds configured ceilings.
- Every performance claim is backed by a published, reproducible benchmark.

What it does not promise: that every file becomes smaller, that it beats
every mature compressor on every dataset, or that compression reduces CPU
load.

## 2. Design principles

1. **Lossless correctness first.** Output equals input byte for byte.
2. **Streaming first.** Large inputs never require whole-file buffering.
3. **Bounded resources.** Memory, chunk size, workers, queues, and output
   are always limited.
4. **Modular stages.** Transforms, matchers, entropy coders, and the
   container have independent interfaces.
5. **Adaptive but explainable.** Every selection decision is recorded and
   can be benchmarked.
6. **Safe decoding.** The decoder is simpler than the encoder and treats
   all input as hostile.
7. **Explicit evolution.** Files carry format, codec, and transform identifiers.
8. **Reproducibility.** Benchmarks record hardware, software, settings,
   and dataset hashes.

## 3. High-level architecture

```text
 Rust library  |  CLI  |  HTTP service  |  FFI / Python (later)
                         |
              Public library API (nexacompress)
                         |
              Pipeline / scheduler / limits
                         |
              Analyzer and candidate selector
                         |
        Transforms -> NXC-LZ matcher -> entropy coder
                         |
               NXC container writer
                         |
            Integrity (CRC32C, BLAKE3)
```

The decoder path is deliberately shorter:

```text
NXC reader -> header and limit validation -> record CRC check
          -> codec dispatch by ID -> inverse transform -> bounded output
```

The decoder never runs analysis or heuristics. It follows the identifiers
stored in each chunk.

## 4. Workspace and crates

The workspace starts small. Crates are split further only when a boundary
has proven necessary.

| Crate | Responsibility | Phase |
|---|---|---|
| `nxc-core` | Shared types, errors, configuration, limits, codec and transform traits | P0 |
| `nxc-format` | NXC reader and writer, records, CRC32C, BLAKE3 digest | P1 |
| `nxc-codec` | RAW, RLE, NXC-LZ, Huffman, rANS, transforms, analyzer, selector | P1–P5 |
| `nexacompress` | Public library API, pipeline, scheduler, resource accounting | P1 |
| `nxc-cli` | `nxc` command-line tool | P1 |
| `nxc-bench` | Reproducible benchmark harness | P5 (Implemented) |
| `nxc-service` | HTTP service | P6 (Implemented) |
| `nxc-gui` | Optional desktop GUI (`eframe`) with Archive Preview | Optional (Experimental) |
| `nxc-setup` | Optional standalone Windows GUI installer | Optional (Experimental) |
| `fuzz/` | `cargo-fuzz` targets (not a published crate) | P7 (Targets ready) |

```text
NexaCompress/
├── Cargo.toml          # workspace
├── LICENSE             # Apache-2.0
├── NOTICE
├── README.md
├── CHANGELOG.md
├── docs/
│   ├── ARCHITECTURE.md
│   ├── ALGORITHM.md
│   ├── FORMAT_SPEC.md
│   ├── INTEGRATION_DESIGN.md
│   ├── RESOURCE_AWARE_ARCHITECTURE.md
│   ├── RESPONSIBLE_USE_POLICY.md
│   ├── SECURITY_MODEL.md
│   ├── USER_GUIDE.md
│   ├── SECURITY_MODEL.md
│   └── ROADMAP.md
├── crates/
│   ├── nxc-core/
│   ├── nxc-format/
│   ├── nxc-codec/
│   ├── nexacompress/
│   ├── nxc-cli/
│   ├── nxc-bench/
│   ├── nxc-service/
│   └── nxc-gui/        # optional desktop GUI
├── fuzz/
├── tests/
│   ├── roundtrip/
│   ├── corruption/
│   ├── golden/
│   └── compatibility/
└── docker/
```

## 5. Processing model

### 5.1 Chunking

Input is read through a bounded buffer and split into independently
decodable chunks. Candidate writer chunk sizes for benchmarking are
256 KiB, 1 MiB, and 4 MiB; the format ceiling is 64 MiB. The default is
chosen from benchmark evidence, not assumed.

Independent chunks enable parallelism, corruption isolation, and partial
extraction, at the cost of matches not crossing chunk boundaries. A
solid mode that shares history across chunks is a possible future format
feature, tracked in §12.

### 5.2 Analyzer

A bounded, deterministic analyzer estimates, per chunk or per sample:

- byte histogram and order-0 entropy;
- run-length statistics;
- local repetition and match density;
- likely already-compressed or encrypted content;
- suitability for delta or shuffle transforms (fixed-width numeric patterns).

The analyzer never trusts file extensions or caller-supplied MIME types.

### 5.3 Candidate selection

The selector tries a small, profile-dependent set of pipelines on a
bounded sample and picks the smallest result that fits the active
resource budget. Cost includes payload, parameters, and per-chunk framing.
If nothing beats RAW, the chunk is stored RAW. The chosen codec and
transform IDs are recorded in the chunk; decoding never depends on
heuristics.

### 5.4 Parallelism

Parallel work happens only across independent chunks. A global memory
budget and bounded queues cap in-flight work, and output order is
preserved. Worker counts default conservatively and are always
configurable. See `RESOURCE_AWARE_ARCHITECTURE.md`.

## 6. Integration model

One engine, several surfaces. The Rust library is the foundation; the CLI
and the HTTP service are consumers of the same public API and contain no
codec or format logic of their own. The library works without the
service. The service is independently deployable for clients that cannot
link Rust. See `INTEGRATION_DESIGN.md`.

## 7. Profiles and resource policies

Two independent axes:

| Axis | Values | Controls |
|---|---|---|
| Compression profile | `fast`, `balanced` (default), `max` | How hard the engine searches for redundancy |
| Resource policy | `low`, `normal` (default), `high` | How much of the host the engine may use |

Named presets are combinations of the two, mapped to explicit values:

| Preset | Profile | Policy |
|---|---|---|
| Low Resource | `balanced` | `low` |
| Balanced (default) | `balanced` | `normal` |
| High Throughput | `fast` | `high` |
| Maximum Compression | `max` | `normal` |

A profile never overrides a hard resource ceiling. If `max` would exceed
the budget, the engine reduces its search effort instead.

## 8. Error model

Errors are structured and distinguish at least:

- I/O failure;
- invalid magic or unsupported format version;
- malformed header, metadata, or record;
- unknown mandatory flag, tag, codec, transform, or record type;
- truncated stream (missing records, END, or trailer);
- checksum or digest mismatch;
- resource limit exceeded (memory, chunk, output, time);
- invalid codec stream;
- cancelled operation.

## 9. Platform support

| Platform | Role | Notes |
|---|---|---|
| Linux x86_64, aarch64 | Primary: library, CLI, service | cgroup v2 limits respected by the service |
| Windows x86_64 | Library and CLI; service supported as a native process | Limits enforced by internal accounting; Job Objects evaluated later |
| Docker | Official service and CLI images (Linux base) | Non-root user, read-only root filesystem where practical |

CI builds and tests on Linux and Windows for every change.

## 10. Security boundaries

NXC files and service requests are untrusted. The decoder validates every
field, uses checked arithmetic, caps every allocation, rejects unknown
mandatory features, and avoids unbounded recursion. CRC32C and BLAKE3
detect accidental corruption only. Confidentiality and authenticity come
from the optional sealed mode. See `SECURITY_MODEL.md`.

### 10.1 Media preservation policy

NexaCompress treats media (`JPEG`, `PNG`, `MP4`, `MKV`, `MP3`, `FLAC`,
`WAV`, `PDF`) and structured data (`SQL`, `JSON`, `CSV`, databases,
source code) as **byte-exact** payloads. It never performs hidden lossy
transcoding or format-specific re-encoding; incompressible media chunks
fall back to `RAW` passthrough.

## 11. Resource-aware execution

Resource control is a core concern, not only a service feature. Every
execution context has explicit limits for memory, chunk size, workers,
in-flight chunks, queue depth, and output size. Backpressure pauses input
reads when downstream work falls behind. Cancellation and failure release
buffers and workers without touching the source. See
`RESOURCE_AWARE_ARCHITECTURE.md`.

## 12. Open decisions

| Decision | Resolved by | Phase |
|---|---|---|
| Default writer chunk size | Benchmark across the dataset matrix | P5 |
| NXC-LZ window, hash, and search strategy | Benchmark and memory profiling | P2–P5 |
| Huffman vs rANS as default entropy stage | Benchmark | P5 |
| Solid (cross-chunk) mode | Ratio gain vs parallelism and safety cost | after P5 |
| Default worker counts per policy | Benchmark on supported platforms | P4 |
| Sealed mode algorithms and key handling | Security review | after 1.0 |
| HTTP framework and async runtime | Dependency review | P6 |
| Minimum supported Rust version (MSRV) | Set to `1.85` (edition `2024`) | P0 (decided) |

Dependencies must be compatible with Apache-2.0 distribution (for example
MIT, Apache-2.0, BSD, ISC, Zlib). Checked in CI with `cargo-deny`.

No performance claim is valid until it is supported by reproducible
measurements.
