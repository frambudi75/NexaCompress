# NexaCompress — NXC Container Format Specification

| | |
|---|---|
| **Status** | Draft — Provisional (`format_major = 1`, compatibility not yet frozen) |
| **Format name** | NXC |
| **File extension** | `.nxc` |
| **Byte order** | Little-endian for all fixed-width integers |
| **Scope** | Lossless, chunked, streamable compression container |

> [!WARNING]
> This layout is provisional. It is frozen only after a working writer and
> reader, published test vectors, golden files, fuzzing, and a security
> review exist (see §13). Any file written with format major `0` may become
> unreadable by later builds.

## 1. Goals

- Identify the format reliably, including detection of text-mode transfer damage.
- Support version negotiation and safe rejection of unknown features.
- Store independently decodable chunks, each with its own codec and transform.
- Permit sequential (non-seekable) writing and reading.
- Detect truncation, including truncation exactly at a chunk boundary.
- Bound every allocation a decoder makes, before it makes it.
- Detect accidental corruption per chunk and for the whole content.
- Add future codecs without ambiguous interpretation.

## 2. Container layout

```text
+---------------------------+
| Stream header (32 bytes)  |
+---------------------------+
| Metadata block (optional) |
+---------------------------+
| CHUNK record              |
| CHUNK record              |
| ...                       |
+---------------------------+
| INDEX record (optional)   |
+---------------------------+
| END record (mandatory)    |
+---------------------------+
| Trailer (8 bytes)         |
+---------------------------+
```

A stream with no CHUNK records is valid and represents empty input.
The END record and trailer are **mandatory**: a stream without them is
truncated and must be rejected.

## 3. Stream header

| Offset | Size | Field | Rules |
|---:|---:|---|---|
| 0 | 4 | `magic` | Bytes `89 4E 58 43` (`\x89` `N` `X` `C`) |
| 4 | 2 | `format_major` | `1` for NXC v1; incompatible generations increment this |
| 6 | 2 | `format_minor` | Compatible feature revision |
| 8 | 4 | `header_flags` | See §3.1 |
| 12 | 8 | `declared_original_size` | Total uncompressed bytes; `0xFFFF_FFFF_FFFF_FFFF` means unknown |
| 20 | 4 | `max_chunk_size` | Largest uncompressed chunk in this stream; `1 ..= 64 MiB` |
| 24 | 4 | `metadata_length` | Bytes of the metadata block that follows; `0 ..= 65 540` |
| 28 | 4 | `header_crc32c` | CRC32C of bytes `0..28` |

The magic is deliberately not tied to the format version. The leading
non-ASCII byte `0x89` exposes 7-bit and text-mode transfer corruption,
following the approach used by PNG.

`declared_original_size` is untrusted. When known, it must equal the END
record's `total_uncompressed`; a mismatch is a format error.

### 3.1 Header flags

| Bits | Class | Meaning |
|---|---|---|
| 0 | mandatory | `CONTENT_DIGEST`: the END record carries a BLAKE3-256 digest of the uncompressed content |
| 1–15 | mandatory | Reserved; must be zero. A reader rejects any unknown set bit |
| 16–31 | optional | Reserved; must be written as zero. A reader ignores unknown set bits |

## 4. Metadata block

Present only when `metadata_length > 0`. It is a sequence of TLV entries
followed by a CRC32C of the entries. `metadata_length` includes the
trailing 4-byte CRC.

| Size | Field |
|---:|---|
| 2 | `tag` |
| 2 | `length` (value bytes, `0 ..= 4096`) |
| `length` | `value` |

Tags with bit `0x8000` set are mandatory: a reader that does not know the
tag rejects the stream. Unknown optional tags are skipped using `length`.
A tag may appear at most once.

| Tag | Name | Value |
|---|---|---|
| `0x0001` | `original_name` | UTF-8 base name, no path separators, `≤ 255` bytes |
| `0x0002` | `media_hint` | UTF-8 advisory string; never trusted as content type |
| `0x0003` | `creator` | UTF-8 tool name and version |
| `0x0004` | `profile` | UTF-8 compression profile name used by the writer |

Metadata is never executable and never treated as proof of content type.
Absolute paths and directory components are prohibited (see
`SECURITY_MODEL.md`).

## 5. Records

Every record starts with a 1-byte `record_type`.

| Type | Record |
|---|---|
| `0x01` | CHUNK |
| `0x02` | INDEX |
| `0x03` | END |
| other | Reserved; reject |

Record order is: zero or more CHUNK, then at most one INDEX, then END.
Any other order is a format error.

### 5.1 CHUNK record

| Offset | Size | Field | Rules |
|---:|---:|---|---|
| 0 | 1 | `record_type` | `0x01` |
| 1 | 1 | `codec_id` | See §6 |
| 2 | 1 | `transform_id` | See §7 |
| 3 | 1 | `chunk_flags` | Reserved; must be zero |
| 4 | 8 | `sequence` | Starts at `0`, increments by exactly `1` |
| 12 | 4 | `uncompressed_len` | `1 ..= max_chunk_size` |
| 16 | 4 | `payload_len` | RAW: equal to `uncompressed_len`. Other codecs: `1 ..= uncompressed_len - 1` |
| 20 | 2 | `codec_params_len` | `0 ..= 256` |
| 22 | 2 | `transform_params_len` | `0 ..= 256` |
| 24 | var | `codec_params` | Codec-defined, canonical encoding |
| … | var | `transform_params` | Transform-defined, canonical encoding |
| … | var | `payload` | Encoded bytes |
| … | 4 | `record_crc32c` | CRC32C of every byte from `record_type` through the end of `payload` |

Fixed overhead per chunk is 28 bytes plus parameters.

Rules:

- Zero-length chunks are prohibited.
- A non-RAW payload must be strictly smaller than its uncompressed data. A
  writer whose best candidate does not achieve this must emit RAW. This
  gives every reader a hard per-chunk read bound of `max_chunk_size`.
- Each chunk is independently decodable and must not reference data from
  any other chunk.
- The decoder must produce exactly `uncompressed_len` bytes. Early
  termination, excess output, invalid references, and unconsumed payload
  bytes are errors unless the codec contract defines padding.
- The CRC is verified **before** decoding, so corrupted payloads never reach
  a codec.

### 5.2 INDEX record

Optional. Enables seeking and partial extraction in seekable files.

| Offset | Size | Field |
|---:|---:|---|
| 0 | 1 | `record_type` = `0x02` |
| 1 | 3 | reserved, zero |
| 4 | 8 | `entry_count` (must equal the number of CHUNK records) |
| 12 | 16 × n | entries |
| … | 4 | `record_crc32c` over all preceding bytes of this record |

Entry layout (16 bytes): `record_offset u64` (from start of file),
`record_len u32` (whole CHUNK record including CRC), `uncompressed_len u32`.
Entry `i` describes chunk `sequence = i`.

Index entries are untrusted. Before use, a reader confirms each entry
against the CHUNK record found at that offset (type, sequence, lengths).

### 5.3 END record

| Offset | Size | Field | Rules |
|---:|---:|---|---|
| 0 | 1 | `record_type` | `0x03` |
| 1 | 1 | `end_flags` | bit 0 `DIGEST_PRESENT`, bit 1 `INDEX_PRESENT`; other bits zero |
| 2 | 2 | reserved | zero |
| 4 | 8 | `chunk_count` | Must equal the number of CHUNK records read |
| 12 | 8 | `total_uncompressed` | Must equal the sum of `uncompressed_len` |
| 20 | 8 | `index_offset` | Offset of the INDEX record, or `0` when absent |
| 28 | 0 or 32 | `content_digest` | BLAKE3-256 of the uncompressed content, if `DIGEST_PRESENT` |
| … | 4 | `record_crc32c` | CRC32C of all preceding bytes of this record |

`DIGEST_PRESENT` must equal the header `CONTENT_DIGEST` flag.
`INDEX_PRESENT` must match whether an INDEX record was read.

### 5.4 Trailer

| Size | Field |
|---:|---|
| 4 | `end_record_len` (length of the END record including its CRC) |
| 4 | `end_magic` = `43 58 4E 89` (`magic` reversed) |

The trailer lets a seekable reader locate END and INDEX from the end of
the file. After the trailer the stream must end; trailing bytes are an
error.

## 6. Codec identifiers

A codec ID names the complete payload coding contract. It never includes
a transform.

| ID | Codec | Notes |
|---:|---|---|
| 0 | RAW | Payload is the (transformed) data verbatim |
| 1 | RLE | Run-length coding; test fixture and fast path |
| 2 | NXC-LZ | LZ tokens, fixed-width token encoding |
| 3 | NXC-LZ + Huffman | LZ tokens, canonical Huffman entropy stage |
| 4 | NXC-LZ + rANS | LZ tokens, rANS entropy stage |
| 5 | Huffman | Order-0 canonical Huffman over bytes, no matching |
| 6–239 | Reserved | Assigned only by this specification |
| 240–255 | Experimental | Never valid in a file with `format_major ≥ 1` |

The exact payload and parameter encoding of each codec is defined in its
own section of `ALGORITHM.md` together with test vectors. A codec is not
enabled in the writer until that definition exists.

## 7. Transform identifiers

| ID | Transform | Parameters |
|---:|---|---|
| 0 | None | none (`transform_params_len = 0`) |
| 1 | Delta | `width u8` ∈ {1, 2, 4, 8} |
| 2 | Byte shuffle | `width u8` ∈ {2, 4, 8} |
| 3 | Bit shuffle | `width u8` ∈ {2, 4, 8} |
| 4–239 | Reserved | |
| 240–255 | Experimental | Never valid in a file with `format_major ≥ 1` |

Composition order is fixed:

- **Encode:** input chunk → transform → codec → payload.
- **Decode:** payload → codec decode → inverse transform → output chunk.

`uncompressed_len` is the length of the final output, after inverse
transform. Transforms defined here are length-preserving; trailing bytes
that do not fill a whole element pass through unchanged.

## 8. Integrity

| Layer | Mechanism | Detects |
|---|---|---|
| Header | CRC32C of bytes `0..28` | Header corruption |
| Metadata | CRC32C of TLV entries | Metadata corruption |
| Chunk | CRC32C of encoded record, checked before decoding | Corrupt payloads, lengths, codec IDs |
| Content | BLAKE3-256 of uncompressed bytes (optional, default on) | Encoder bugs, decoder bugs, mis-assembled streams |
| Stream | Mandatory END record and trailer | Truncation, including at chunk boundaries |

CRC32C and BLAKE3 here detect **accidental** change only. Anyone who can
modify the file can recompute them. Authenticity and confidentiality are
provided only by the separate sealed mode described in
`SECURITY_MODEL.md`.

## 9. Limits

Format ceilings are absolute. Reader limits are configurable but can only
be lowered below the ceiling.

| Item | Format ceiling | Default reader limit |
|---|---|---|
| `max_chunk_size` | 64 MiB | 64 MiB |
| Metadata block | 65 540 bytes | 65 540 bytes |
| Metadata value | 4096 bytes | 4096 bytes |
| Codec / transform params | 256 bytes each | 256 bytes each |
| Chunk count | 2⁶⁴ − 1 | configurable |
| Total output | none | **must be set** for untrusted input (service, library untrusted-input APIs) |
| Decoder memory | none | configurable; derived from chunk limit and worker count |

Readers check every declared value against the limits before allocating
memory, and use checked arithmetic for every length and offset
calculation. Output limits are enforced while writing, not only from
declared values.

## 10. Reader validation order

1. Read 32 bytes, check magic, verify `header_crc32c`.
2. Reject unsupported `format_major` and unknown mandatory flags.
3. Validate `max_chunk_size` and `metadata_length` against limits.
4. Read and verify metadata; reject unknown mandatory tags.
5. For each record: read type; for CHUNK, read the fixed 24-byte header,
   validate every length against limits, read the rest, verify CRC, check
   sequence, then decode into a buffer of exactly `uncompressed_len`.
6. On END: verify CRC, counts, totals, digest, and trailer; confirm EOF.

Any failure stops decoding. Output already written for a failed stream is
never reported as a valid result.

## 11. Versioning and compatibility

- `format_major` changes may break compatibility. Major `0` carries no promise.
- `format_minor` changes may add optional features that older readers can skip.
- Unknown mandatory flags, metadata tags, codecs, transforms, or record
  types are rejected with a specific error.
- Published identifiers are never reused.
- Every stable release ships golden files and expected decoded hashes for
  every codec and transform.

## 12. Security considerations

NXC files are untrusted input. Readers never trust declared sizes,
counts, offsets, or index entries. Decompression is bounded and streams
output incrementally. Corruption is reported, never silently skipped.
See `SECURITY_MODEL.md` for the full threat model.

## 13. Required before format freeze (`format_major = 1`)

1. Byte-exact payload specification for every enabled codec and transform.
2. Published test vectors for every checksum and record type.
3. Golden files for every codec, transform, and flag combination.
4. Fuzzing campaign over the reader and every decoder.
5. Final default reader limits backed by benchmark and security review.
6. Independent review of this document against the implementation.
