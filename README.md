# NexaCompress

A lossless compression engine written in Rust, with its own container
format (NXC v1) and native codecs. It aims for small output while keeping
CPU, memory, and I/O use inside hard limits, and treats every input as
untrusted.

## Features

- **Lossless:** byte-exact round trips verified with per-record CRC32C and
  optional BLAKE3-256 content digests.
- **Native codecs & transforms:** `RAW`, `RLE`, `NXC-LZ` (lazy matching),
  canonical `Huffman`, `NXC-LZ + Huffman`, `NXC-LZ + rANS`, plus `Delta`,
  `ByteShuffle`, and `BitShuffle` transforms.
- **Resource-bounded:** streaming chunk pipeline, backpressure queues,
  memory budget enforcement, and `low` / `normal` / `high` policies.
- **Safe decoding:** `#![forbid(unsafe_code)]` in `nxc-core`, `nxc-format`,
  and `nxc-codec`; upfront bounds checking; atomic temp-file writes.
- **Embeddable:** Rust library (`nexacompress`), `nxc` CLI, and
  `nxc-service` HTTP API + Docker image.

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
| [Architecture](docs/ARCHITECTURE.md) | Vision, crates, processing model, profiles, open decisions |
| [Algorithm](docs/ALGORITHM.md) | Analyzer, NXC-LZ, transforms, entropy coding, wire specs |
| [Format specification](docs/FORMAT_SPEC.md) | NXC v1 binary layout, identifiers, integrity, limits |
| [Integration design](docs/INTEGRATION_DESIGN.md) | Library API and HTTP service contract |
| [Resource-aware architecture](docs/RESOURCE_AWARE_ARCHITECTURE.md) | Bounded pipeline, memory accounting, policies |
| [Security model](docs/SECURITY_MODEL.md) | Threat model, decoder safety, planned sealed mode |
| [Security policy](SECURITY.md) | Vulnerability reporting and supported versions |
| [Roadmap](docs/ROADMAP.md) | Phases, acceptance criteria, release gates |

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE).
