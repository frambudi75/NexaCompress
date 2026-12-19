# Changelog

## 0.9.0 (Release Candidate)

- Draft NXC v1 container format (`format_major = 1, format_minor = 0`, not yet frozen).
- Implemented codecs: `RAW`, `RLE`, `NXC-LZ` (bounded hash chain + lazy matching),
  canonical `Huffman`, `NXC-LZ + Huffman`, and `NXC-LZ + rANS`.
- Implemented transforms: `Delta`, `ByteShuffle`, and `BitShuffle`.
- Adaptive `fast`, `balanced`, and `max` profiles with automatic `RAW` fallback.
- Bounded parallel chunk pipeline, memory budget planning, cooperative
  cancellation (`CancelToken`), progress reporting, and optional seekable `INDEX`.
- `nxc` CLI (`compress`, `decompress`, `info`, `test`, `benchmark`).
- `nxc-service` HTTP/1.1 API with Bearer auth, bounded headers/connections,
  job TTL cleanup, and `Dockerfile`.
- Optional `nxc-gui` desktop app, `nxc-bench` harness, `cargo-fuzz` targets,
  and `SECURITY.md`.
