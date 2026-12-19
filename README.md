# NexaCompress

A lossless compression engine written in Rust, with its own container
format (NXC v1) and native codecs. It aims for small output while keeping
CPU, memory, and I/O use inside hard limits, and treats every input as
untrusted.

> [!NOTE]
> Current workspace version is `0.9.0` (release candidate). The NXC v1
> format (`format_major = 1`) is **provisional and not frozen** until
> the `cargo-fuzz` campaign and external baseline benchmarks pass.

## Implementation Status

| Component | Status | Notes |
|---|---|---|
| NXC v1 container (`nxc-format`) | Implemented | CRC32C per record, BLAKE3 digest, mandatory `END`, seekable `INDEX` |
| `RAW` (0), `RLE` (1), `NXC-LZ` (2) | Implemented | Bounded hash chain, lazy lookahead, strict decoder validation |
| `Huffman` (5), `NXC-LZ + Huffman` (3), `NXC-LZ + rANS` (4) | Implemented | Canonical 15-bit Huffman and 32-bit rANS |
| `Delta`, `ByteShuffle`, `BitShuffle` | Implemented | Length-preserving reversible transforms |
| Streaming pipeline & resource limits | Implemented | `plan_pipeline()`, bounded `sync_channel` queues, `CancelToken` |
| `nxc` CLI & `nxc-service` HTTP API | Implemented | Shared `nexacompress` engine; Docker image verified on Linux |
| `nxc-gui` desktop app | Experimental | Optional Windows/Linux GUI (`eframe`) |
| Sealed (AEAD) mode & solid mode | Planned | Scheduled after `1.0.0` |

## Media Preservation Policy

NexaCompress is **strictly lossless**. Already-compressed media (`JPEG`,
`PNG`, `MP4`, `MKV`, `MP3`, `PDF`) and archives are never re-encoded or
altered; chunks that do not shrink are stored `RAW` with byte-exact
restoration.

## Build & Install

Requires Rust 1.85 or newer:

```bash
cargo build --release --bin nxc --bin nxc-service
```

## CLI Usage

```bash
nxc compress input.bin -o output.nxc [--profile fast|balanced|max] [--policy low|normal|high] [--index]
nxc decompress output.nxc -o restored.bin
nxc info output.nxc
nxc test output.nxc
nxc benchmark input.bin
```

## HTTP Service

```bash
NXC_SERVICE_TOKEN="replace-with-secret" NXC_BIND_ADDR="127.0.0.1:8080" nxc-service
```

Or via Docker (`docker/Dockerfile`). Expose over the network behind a TLS
reverse proxy.

## Documentation

| Document | Contents |
|---|---|
| [Architecture](docs/ARCHITECTURE.md) | Vision, crates, processing model, media preservation, open decisions |
| [Algorithm](docs/ALGORITHM.md) | Analyzer, NXC-LZ, transforms, entropy coding, wire specs |
| [Format specification](docs/FORMAT_SPEC.md) | NXC v1 binary layout, identifiers, integrity, limits |
| [Integration design](docs/INTEGRATION_DESIGN.md) | Library API and HTTP service contract |
| [Resource-aware architecture](docs/RESOURCE_AWARE_ARCHITECTURE.md) | Bounded pipeline, memory accounting, policies |
| [Security model](docs/SECURITY_MODEL.md) | Threat model, decoder safety, atomic writes, planned sealed mode |
| [Security policy](SECURITY.md) | Vulnerability reporting and supported versions |
| [Roadmap](docs/ROADMAP.md) | Phases, acceptance criteria, release gates |

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE).
