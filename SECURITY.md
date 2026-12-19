# Security Policy

## Reporting a vulnerability

If you discover a security vulnerability in NexaCompress (such as a decoder
panic, unbounded memory allocation, path traversal, or authentication
bypass), please report it privately rather than opening a public issue:

- **Preferred:** GitHub Security Advisories on this repository.
- Include the crate version, reproduction input or steps, and expected vs.
  actual behavior.

We will acknowledge reports within 72 hours and coordinate a fix and
advisory before public disclosure.

## Supported versions

| Version | Supported |
|---|---|
| `0.9.x` (pre-1.0 release candidate) | Yes |
| `< 0.9.0` | No |

## Security guarantees and boundaries

- **Untrusted input:** All `.nxc` streams and HTTP requests are treated as
  untrusted. Decoders validate lengths and arithmetic before allocation.
- **Integrity vs. authenticity:** CRC32C and BLAKE3 detect accidental
  corruption only. They do not protect against deliberate tampering by an
  attacker who can modify and re-checksum the file.
- **No `unsafe` in core:** `nxc-core`, `nxc-format`, and `nxc-codec` enforce
  `#![forbid(unsafe_code)]`.
