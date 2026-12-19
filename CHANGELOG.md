# Changelog

## 1.0.0

- Frozen NXC container format at `format_major = 1, format_minor = 0`.
- Native codecs: `RAW`, `RLE`, `NXC-LZ` (with lazy matching), canonical
  `Huffman`, `NXC-LZ + Huffman`, and `NXC-LZ + rANS`.
- Reversible transforms: `Delta`, `ByteShuffle`, and `BitShuffle`.
- Adaptive `fast`, `balanced`, and `max` profiles with automatic `RAW` fallback.
- Bounded parallel chunk pipeline, memory accounting, cooperative
  cancellation (`CancelToken`), and optional seekable `INDEX`.
- `nxc` CLI (`compress`, `decompress`, `info`, `test`, `benchmark`).
- `nxc-service` HTTP/1.1 API with Bearer auth, async jobs, and `Dockerfile`.
- `nxc-bench` benchmark harness, `cargo-fuzz` targets, and `SECURITY.md`.
