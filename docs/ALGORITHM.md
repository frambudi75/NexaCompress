# NexaCompress — Algorithm Design

| | |
|---|---|
| **Status** | Release Candidate (`0.9.0`) — all MVP codecs implemented and tested |
| **Objective** | Universal lossless compression with small output and bounded CPU and memory |

## 1. Strategy

Each chunk passes through an optional reversible transform, a codec, and
a RAW fallback check. The native codec family is **NXC-LZ**: an LZ-style
matcher followed by an entropy stage. The name identifies a codec under
development; it implies no performance level yet.

```text
Input chunk
   |
Bounded analyzer  ->  candidate pipelines (profile-dependent)
   |
Transform (optional: delta / byte shuffle / bit shuffle)
   |
Codec (RLE | NXC-LZ | NXC-LZ + Huffman | NXC-LZ + rANS | Huffman)
   |
Compare actual size incl. framing; payload must be < input
   |
Chunk record, or RAW fallback
```

The decoder reads the codec and transform IDs from the chunk and reverses
the exact pipeline. It never infers the pipeline from payload contents.

## 2. Analyzer

Per chunk or bounded sample, compute a limited feature set:

- byte histogram;
- order-0 Shannon entropy, `H(X) = −Σ p(x) · log2 p(x)`;
- run statistics (longest run, fraction of bytes in runs);
- match density from a cheap hash probe;
- fixed-width periodicity hints for delta and shuffle transforms;
- indicators of already-compressed or encrypted data.

Entropy is a heuristic about the sample, not a bound on what a codec can
achieve: LZ matching can beat order-0 entropy on repetitive data, and
low entropy does not guarantee a given codec wins. Sampling is
deterministic so that the same input and configuration always produce the
same output.

## 3. NXC-LZ

### 3.1 Concept

NXC-LZ represents a chunk as a sequence of literal runs and matches, where
a match is a backward `distance` and a `length` into already-produced
output within the same chunk.

```text
LITERALS("server-01 ")
MATCH(distance = 10, length = 10)
MATCH(distance = 20, length = 20)
```

This illustration is not the wire encoding.

### 3.2 First implementation

Start simple and auditable:

1. Bounded window, never larger than the chunk.
2. Hash a short prefix at the current position.
3. Look up candidate prior positions (single slot, then bounded chains).
4. Extend while bytes agree and limits allow.
5. Emit a match only when its encoded cost is below the equivalent literals.
6. Otherwise extend the literal run.
7. Update the hash structures for consumed positions.

Correctness and predictable memory come before aggressive match search.
Higher profiles add lazy matching and deeper chains later, gated by
benchmarks.

### 3.3 Tuning parameters (internal)

Window size, minimum and maximum match length, hash table size, chain
depth, lazy-match lookahead, and literal-run threshold. These are
internal until benchmark evidence justifies exposing any of them.

### 3.4 Invariants

- A match references only bytes already produced in the same chunk.
- `distance ≥ 1` and `distance ≤` bytes produced so far.
- Overlapping matches (`length > distance`) are valid and copy byte by
  byte in forward order.
- Total output never exceeds the chunk's `uncompressed_len`.
- All arithmetic is checked; no panics on malformed input.

## 4. Reversible transforms

Transforms are length-preserving, identified by `transform_id`, and
parameterized by `transform_params` (see `FORMAT_SPEC.md` §7).

### 4.1 Delta (ID 1)

For elements of `width` bytes, read as little-endian unsigned integers:

- `d[0] = x[0]`
- `d[i] = (x[i] − x[i−1]) mod 2^(8·width)` for `i > 0`

The inverse is cumulative addition modulo `2^(8·width)`. Trailing bytes
that do not fill a whole element are copied unchanged. Useful for
counters, timestamps, and numeric columns; harmful on general text, so
the selector must measure rather than assume.

### 4.2 Byte shuffle (ID 2) and bit shuffle (ID 3)

Group byte position `k` (or bit plane `k`) of every `width`-byte element
together. This exposes repetition in numeric arrays. The inverse is exact
regrouping; trailing partial elements pass through unchanged.

### 4.3 Context modeling

Context modeling can improve ratio on structured data but sharply raises
CPU and memory. It stays out of the MVP and is prototyped only after a
stable baseline exists, and only within the `max` profile's budget.

## 5. Entropy coding

### 5.1 Canonical Huffman (first)

Chosen first because it is straightforward to inspect and test. The codec
definition must specify: alphabets (literals, lengths, distances), code-
length table encoding, maximum code length, bit order, padding, and exact
output-length semantics. Invalid, oversubscribed, or incomplete code-length
tables are rejected.

### 5.2 rANS (later)

Evaluated after Huffman is correct. It may give better ratio at similar
decode speed, but needs careful normalization, state serialization, and
extensive tests.

### 5.3 Choosing between them

Compare encoded size, encode and decode throughput, memory, and
robustness on the benchmark matrix. Neither is assumed superior.

## 6. Adaptive candidate selection

For each candidate:

`total_cost = payload_bytes + codec_params_bytes + transform_params_bytes + record_overhead`

Candidates that exceed the active CPU, memory, or time budget are
skipped. The smallest acceptable candidate wins. If none produces a
payload strictly smaller than the input, the chunk is written RAW.

| Profile | Analysis | Candidate set (initial) |
|---|---|---|
| `fast` | Histogram only, small sample | RAW, RLE, NXC-LZ (shallow search) |
| `balanced` | Histogram, runs, match probe | RAW, RLE, NXC-LZ + Huffman, Huffman; delta when hinted |
| `max` | Full feature set, larger sample | All codecs and transforms, deeper LZ search, rANS |

Selection is deterministic for a fixed input and configuration.

## 7. Already-compressed and encrypted data

JPEG, most PNG, MP4, ZIP, gzip, and encrypted data rarely shrink further.
The analyzer flags likely cases so the selector can skip expensive
candidates; RAW storage is then the correct, cheap result. Extensions are
never used as the deciding signal.

## 8. Codec wire specifications

Each codec gets a byte-exact subsection here before it is enabled in the
writer:

| Codec | Specification status |
|---|---|
| RAW (0) | Implemented: payload is the transformed chunk verbatim |
| RLE (1) | Implemented (§8.1) |
| NXC-LZ (2) | Implemented (§8.2) |
| NXC-LZ + Huffman (3) | Implemented (§8.4) |
| NXC-LZ + rANS (4) | Implemented (§8.5) |
| Huffman (5) | Implemented (§8.3) |

### 8.1 RLE (ID 1)

`codec_params` is empty. The payload is a sequence of tokens:

- Control byte `c < 128`: literal run of `c + 1` (`1..=128`) bytes, followed by those bytes verbatim.
- Control byte `c >= 128`: repeat run of `c - 128 + 3` (`3..=130`) bytes, followed by 1 byte to repeat.

Test vector: `b"AAABBBBC"` -> `80 41 81 42 00 43` (6 bytes).

### 8.2 NXC-LZ (ID 2)

`codec_params` is empty. The payload is a sequence of tokens starting with a 1-byte `tag`:

- `tag & 0x80 == 0` (literal): `len = (tag & 0x7F) + 1` (`1..=128`), followed by `len` literal bytes.
- `tag & 0x80 != 0` (match):
  - `len_code = tag & 0x3F`. If `len_code < 63`, `match_len = len_code + 4` (`4..=66`). If `len_code == 63`, read 1 byte `ext` and `match_len = 67 + ext` (`67..=322`).
  - If `tag & 0x40 == 0`, read `u16` LE `dist_minus_1`; else read `u32` LE `dist_minus_1`. `distance = dist_minus_1 + 1` (`>= 1` and `<=` bytes decoded so far).
  - Overlapping matches (`match_len > distance`) copy byte-by-byte in forward order.

Test vector: `b"abcdabcd"` -> `03 61 62 63 64 80 03 00` (8 bytes: 4 literals + match `distance=4, length=4`).

### 8.3 Canonical Huffman (ID 5)

`codec_params` is empty. Payload layout:

- `num_symbols_minus_1: u8` (`0..=255`, representing `1..=256` active symbols).
- `num_symbols` pairs of `(symbol: u8, code_len: u8)`.
- If `num_symbols == 1`: `code_len` must be `0`, no bitstream follows, and the decoder emits `expected_len` copies of `symbol`.
- Otherwise: `code_len` is `1..=15`, Kraft sum must equal `2^15`, canonical codes are assigned in `(code_len, symbol)` order, bits are packed MSB-first, and unused trailing bits in the final byte must be `0`.

Test vector: `b"AAAA"` -> `00 41 00` (3 bytes).

### 8.4 NXC-LZ + Huffman (ID 3)

`codec_params` is 4 bytes: `lz_len: u32` LE (byte length of the intermediate NXC-LZ stream, bounded by `<= max(256, uncompressed_len + uncompressed_len / 4)`). The payload is the canonical Huffman encoding (§8.3) of the NXC-LZ (§8.2) byte stream.

### 8.5 NXC-LZ + rANS (ID 4)

`codec_params` is 4 bytes: `lz_len: u32` LE (same bound as §8.4). Payload layout for 32-bit rANS (`M = 4096`, `L = 65536`):

- `num_symbols_minus_1: u8` (`0..=255`).
- `num_symbols` entries of `(symbol: u8, freq: u16 LE)`, summing to `4096`.
- If `num_symbols == 1`: no state or words follow; decoder emits `lz_len` copies of `symbol`.
- Otherwise: `initial_state: u32 LE` (`>= 65536`), followed by 16-bit LE renormalization words in forward decode order. Final state after decoding `lz_len` bytes must equal `65536`.

## 9. Correctness and tests

Every codec and transform requires:

- empty-chunk rejection and single-byte inputs;
- short, repetitive, random, and boundary-size inputs;
- maximum-distance and overlapping matches;
- malformed tokens, truncated payloads, and output-overrun attempts;
- property tests: `decompress(compress(x)) == x` over random and adversarial inputs;
- differential tests against a simple reference decoder where practical;
- a fuzz target for every decoder.

## 10. Benchmark methodology

Record: dataset name and BLAKE3 hash; input size; codec, profile, policy,
and parameters; output size including container overhead; compression and
decompression throughput; peak RSS; CPU time; CPU model, core count, RAM,
OS, compiler version and flags; cache state and repetition count with
variance.

Baselines: current stable Zstandard, LZ4, Brotli, gzip, and xz at
comparable settings. Report per-dataset and aggregate results, and never
hide datasets where NexaCompress loses.

## 11. Development sequence

1. RAW framing and exact round trip.
2. RLE as a simple codec and test fixture.
3. NXC-LZ tokenization and strict decoder.
4. Canonical Huffman and the Huffman-only codec.
5. Adaptive selection with RAW fallback; `fast`, `balanced`, `max` profiles.
6. Delta and shuffle transforms.
7. rANS evaluation.
8. Match-search tuning and parallel chunk execution.

The first goal is a correct, measurable codec, not a claim of beating
mature compressors.
