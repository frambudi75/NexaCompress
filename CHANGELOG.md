# Changelog

## 0.9.1 (Release Candidate)

- `nxc-service` multi-user RBAC tokens (`NXC_SERVICE_TOKENS`), per-user job
  isolation (`403`), and per-user job quota.
- GUI shows a hint when output stays ≥ 90% of input (already-compressed media such
  as JPG/MP4/ZIP), so a small gain is not mistaken for a failure.
- Release assets ship with `SHA256SUMS.txt`; website adds Open Graph/Twitter
  preview image (`web/og.png`).

## 0.9.0 (Release Candidate)

- Draft NXC v1 container format (`format_major = 1, format_minor = 0`, not yet frozen).
- Implemented codecs: `RAW`, `RLE`, `NXC-LZ` (bounded hash chain + lazy matching),
  canonical `Huffman`, `NXC-LZ + Huffman`, and `NXC-LZ + rANS`.
- Implemented transforms: `Delta`, `ByteShuffle`, and `BitShuffle`.
- Adaptive `fast`, `balanced`, and `max` profiles with automatic `RAW` fallback.
- Bounded parallel chunk pipeline, memory budget planning, cooperative
  cancellation (`CancelToken`), progress reporting, and optional seekable `INDEX`.
- `nxc` CLI (`compress`, `decompress`, `info`, `test`, `benchmark`), including
  folder compression/extraction (`--dir`, `--auto`), overwrite guard (`--force`),
  and directory boundary sandboxing (`--allow-dir`).
- `nxc-service` HTTP/1.1 API with Bearer auth, bounded headers/connections,
  per-IP auth-failure throttling (`429`), JSONL security audit log (`NXC_AUDIT_LOG`),
  job TTL cleanup, and `Dockerfile`.
- Windows desktop GUI (`nxc-gui`) with WinRAR-style Archive Preview and silent
  Explorer right-click submenu, plus NSIS installer (`installer/NexaCompress.nsi`).
- Security & user docs: `docs/RESPONSIBLE_USE_POLICY.md`, NexaGuard (`NG-01`–`NG-12`)
  in `docs/SECURITY_MODEL.md`, `docs/USER_GUIDE.md` / `USER_GUIDE.pdf`, `nxc-bench`,
  `cargo-fuzz` targets, and `SECURITY.md`.
