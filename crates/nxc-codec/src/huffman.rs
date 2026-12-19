//! Canonical Huffman entropy coding (CodecId::Huffman = 5, CodecId::NxcLzHuffman = 3).

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use nxc_core::{Codec, CodecId, Error, Result};

use crate::lz::NxcLzCodec;

const MAX_CODE_LEN: u8 = 15;
const KRAFT_TARGET: u32 = 1 << MAX_CODE_LEN;

/// Order-0 canonical Huffman codec over raw bytes.
#[derive(Debug, Clone, Copy, Default)]
pub struct HuffmanCodec;

/// NXC-LZ followed by canonical Huffman entropy coding.
#[derive(Debug, Clone, Copy, Default)]
pub struct NxcLzHuffmanCodec;

impl Codec for HuffmanCodec {
    fn id(&self) -> CodecId {
        CodecId::Huffman
    }

    fn encode(&self, input: &[u8], out: &mut Vec<u8>) -> Result<Vec<u8>> {
        huffman_encode(input, out)?;
        Ok(Vec::new())
    }

    fn decode(
        &self,
        payload: &[u8],
        params: &[u8],
        expected_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        if !params.is_empty() {
            return Err(Error::InvalidCodecStream(
                "Huffman does not accept parameters",
            ));
        }
        huffman_decode(payload, expected_len, out)
    }
}

impl NxcLzHuffmanCodec {
    /// Encodes `input` with configurable LZ `chain_depth` and `lazy` lookahead.
    pub fn encode_with_options(
        input: &[u8],
        chain_depth: usize,
        lazy: bool,
        out: &mut Vec<u8>,
    ) -> Result<Vec<u8>> {
        let mut lz_buf = Vec::new();
        NxcLzCodec::encode_with_depth(input, chain_depth, lazy, &mut lz_buf)?;
        let lz_len = u32::try_from(lz_buf.len())
            .map_err(|_| Error::LimitExceeded("LZ intermediate stream exceeds u32"))?;
        huffman_encode(&lz_buf, out)?;
        Ok(lz_len.to_le_bytes().to_vec())
    }
}

impl Codec for NxcLzHuffmanCodec {
    fn id(&self) -> CodecId {
        CodecId::NxcLzHuffman
    }

    fn encode(&self, input: &[u8], out: &mut Vec<u8>) -> Result<Vec<u8>> {
        Self::encode_with_options(input, 4, false, out)
    }

    fn decode(
        &self,
        payload: &[u8],
        params: &[u8],
        expected_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        if params.len() != 4 {
            return Err(Error::InvalidCodecStream(
                "NxcLzHuffman requires 4-byte lz_len parameter",
            ));
        }
        let lz_len = u32::from_le_bytes(params.try_into().unwrap()) as usize;
        // Bound intermediate allocation so untrusted params cannot exceed chunk bounds.
        let max_lz = expected_len.saturating_add(expected_len / 4).max(256);
        if lz_len == 0 || lz_len > max_lz {
            return Err(Error::InvalidCodecStream(
                "NxcLzHuffman lz_len parameter out of bounds",
            ));
        }
        let mut lz_buf = Vec::new();
        huffman_decode(payload, lz_len, &mut lz_buf)?;
        NxcLzCodec.decode(&lz_buf, &[], expected_len, out)
    }
}

/// Encodes `input` into `out` using canonical Huffman with max code length 15.
pub(crate) fn huffman_encode(input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    out.clear();
    if input.is_empty() {
        return Err(Error::InvalidCodecStream(
            "cannot Huffman-encode empty input",
        ));
    }

    let mut freqs = [0u32; 256];
    for &b in input {
        freqs[b as usize] += 1;
    }

    let active: Vec<(u8, u32)> = freqs
        .iter()
        .enumerate()
        .filter(|&(_, &f)| f > 0)
        .map(|(s, &f)| (s as u8, f))
        .collect();

    if active.len() == 1 {
        out.push(0); // num_symbols - 1
        out.push(active[0].0);
        out.push(0); // code_len = 0 sentinel for single symbol
        return Ok(());
    }

    let lengths = build_code_lengths(&active);
    let codes = assign_canonical_codes(&lengths)?;

    out.push((active.len() - 1) as u8);
    for &(sym, _) in &active {
        out.push(sym);
        out.push(lengths[sym as usize]);
    }

    let mut bit_buf: u64 = 0;
    let mut bit_count: u8 = 0;
    for &b in input {
        let (code, len) = codes[b as usize];
        bit_buf = (bit_buf << len) | u64::from(code);
        bit_count += len;
        while bit_count >= 8 {
            bit_count -= 8;
            out.push((bit_buf >> bit_count) as u8);
            bit_buf &= (1u64 << bit_count) - 1;
        }
    }
    if bit_count > 0 {
        out.push((bit_buf << (8 - bit_count)) as u8);
    }

    Ok(())
}

/// Decodes a canonical Huffman payload into `out` of exact length `expected_len`.
pub(crate) fn huffman_decode(payload: &[u8], expected_len: usize, out: &mut Vec<u8>) -> Result<()> {
    out.clear();
    if expected_len == 0 || payload.is_empty() {
        return Err(Error::InvalidCodecStream("empty Huffman payload"));
    }

    let num_symbols = (payload[0] as usize) + 1;
    let table_bytes = 1 + num_symbols * 2;
    if payload.len() < table_bytes {
        return Err(Error::InvalidCodecStream("truncated Huffman code table"));
    }

    if num_symbols == 1 {
        let sym = payload[1];
        let len = payload[2];
        if len != 0 || payload.len() != 3 {
            return Err(Error::InvalidCodecStream(
                "invalid single-symbol Huffman header",
            ));
        }
        out.resize(expected_len, sym);
        return Ok(());
    }

    let mut lengths = [0u8; 256];
    let mut seen = [false; 256];
    for i in 0..num_symbols {
        let sym = payload[1 + i * 2];
        let len = payload[1 + i * 2 + 1];
        if seen[sym as usize] {
            return Err(Error::InvalidCodecStream("duplicate Huffman symbol"));
        }
        if len == 0 || len > MAX_CODE_LEN {
            return Err(Error::InvalidCodecStream("invalid Huffman code length"));
        }
        seen[sym as usize] = true;
        lengths[sym as usize] = len;
    }

    let codes = assign_canonical_codes(&lengths)?;
    // Build flat lookup by (len, code) grouped per length for fast, safe decoding.
    let mut by_len: [Vec<(u16, u8)>; (MAX_CODE_LEN as usize) + 1] = Default::default();
    for sym in 0..256 {
        let len = lengths[sym];
        if len > 0 {
            by_len[len as usize].push((codes[sym].0, sym as u8));
        }
    }

    let mut reader = BitReader::new(&payload[table_bytes..]);
    out.reserve(expected_len);

    for _ in 0..expected_len {
        let mut code: u16 = 0;
        let mut decoded = None;
        for entries in by_len.iter().skip(1) {
            let bit = reader.read_bit()?;
            code = (code << 1) | u16::from(bit);
            if let Some(&(_, sym)) = entries.iter().find(|&&(c, _)| c == code) {
                decoded = Some(sym);
                break;
            }
        }
        let sym = decoded.ok_or(Error::InvalidCodecStream("invalid Huffman code"))?;
        out.push(sym);
    }

    reader.finish_zero_padded()?;
    Ok(())
}

struct BitReader<'a> {
    bytes: &'a [u8],
    byte_pos: usize,
    bit_pos: u8,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            byte_pos: 0,
            bit_pos: 0,
        }
    }

    fn read_bit(&mut self) -> Result<u8> {
        if self.byte_pos >= self.bytes.len() {
            return Err(Error::InvalidCodecStream("truncated Huffman bitstream"));
        }
        let bit = (self.bytes[self.byte_pos] >> (7 - self.bit_pos)) & 1;
        self.bit_pos += 1;
        if self.bit_pos == 8 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
        Ok(bit)
    }

    fn finish_zero_padded(&self) -> Result<()> {
        if self.bit_pos == 0 {
            if self.byte_pos != self.bytes.len() {
                return Err(Error::InvalidCodecStream(
                    "trailing bytes in Huffman stream",
                ));
            }
            return Ok(());
        }
        if self.byte_pos + 1 != self.bytes.len() {
            return Err(Error::InvalidCodecStream(
                "trailing bytes in Huffman stream",
            ));
        }
        let mask = (1u8 << (8 - self.bit_pos)) - 1;
        if (self.bytes[self.byte_pos] & mask) != 0 {
            return Err(Error::InvalidCodecStream(
                "non-zero padding bits in Huffman stream",
            ));
        }
        Ok(())
    }
}

fn build_code_lengths(active: &[(u8, u32)]) -> [u8; 256] {
    #[derive(Eq, PartialEq)]
    struct Node {
        freq: u64,
        order: u16,
        left: Option<usize>,
        right: Option<usize>,
        sym: Option<u8>,
    }
    impl Ord for Node {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            self.freq
                .cmp(&other.freq)
                .then_with(|| self.order.cmp(&other.order))
        }
    }
    impl PartialOrd for Node {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }

    let mut nodes = Vec::with_capacity(active.len() * 2);
    let mut heap = BinaryHeap::new();
    for (idx, &(sym, freq)) in active.iter().enumerate() {
        nodes.push(Node {
            freq: u64::from(freq),
            order: idx as u16,
            left: None,
            right: None,
            sym: Some(sym),
        });
        heap.push(Reverse((u64::from(freq), idx as u16, idx)));
    }

    let mut next_order = active.len() as u16;
    while heap.len() > 1 {
        let Reverse((f1, _, i1)) = heap.pop().unwrap();
        let Reverse((f2, _, i2)) = heap.pop().unwrap();
        let parent_idx = nodes.len();
        let freq = f1 + f2;
        nodes.push(Node {
            freq,
            order: next_order,
            left: Some(i1),
            right: Some(i2),
            sym: None,
        });
        heap.push(Reverse((freq, next_order, parent_idx)));
        next_order += 1;
    }

    let mut lengths = [0u8; 256];
    let root = heap.pop().unwrap().0.2;
    let mut stack = vec![(root, 0u8)];
    while let Some((idx, depth)) = stack.pop() {
        if let Some(sym) = nodes[idx].sym {
            lengths[sym as usize] = depth.min(MAX_CODE_LEN);
        } else {
            if let Some(l) = nodes[idx].left {
                stack.push((l, depth + 1));
            }
            if let Some(r) = nodes[idx].right {
                stack.push((r, depth + 1));
            }
        }
    }

    // Rebalance Kraft sum if clamping to MAX_CODE_LEN oversubscribed the tree.
    let mut kraft: u32 = lengths
        .iter()
        .filter(|&&l| l > 0)
        .map(|&l| 1u32 << (MAX_CODE_LEN - l))
        .sum();
    while kraft > KRAFT_TARGET {
        // Increment the longest code that is still < MAX_CODE_LEN.
        let Some(sym) = (0..256)
            .filter(|&s| lengths[s] > 0 && lengths[s] < MAX_CODE_LEN)
            .max_by_key(|&s| lengths[s])
        else {
            break;
        };
        let old = lengths[sym];
        kraft -= 1u32 << (MAX_CODE_LEN - old);
        lengths[sym] = old + 1;
        kraft += 1u32 << (MAX_CODE_LEN - (old + 1));
    }
    while kraft < KRAFT_TARGET {
        // Decrement the shortest code whose promotion keeps kraft <= KRAFT_TARGET.
        let Some(sym) = (0..256)
            .filter(|&s| {
                lengths[s] > 1 && kraft + (1u32 << (MAX_CODE_LEN - lengths[s])) <= KRAFT_TARGET
            })
            .min_by_key(|&s| lengths[s])
        else {
            break;
        };
        let old = lengths[sym];
        kraft += 1u32 << (MAX_CODE_LEN - old);
        lengths[sym] = old - 1;
    }

    lengths
}

fn assign_canonical_codes(lengths: &[u8; 256]) -> Result<[(u16, u8); 256]> {
    let mut kraft: u32 = 0;
    let mut syms: Vec<(u8, u8)> = Vec::new();
    for (sym, &len) in lengths.iter().enumerate() {
        if len > 0 {
            if len > MAX_CODE_LEN {
                return Err(Error::InvalidCodecStream("Huffman code length > 15"));
            }
            kraft += 1u32 << (MAX_CODE_LEN - len);
            syms.push((len, sym as u8));
        }
    }
    if kraft != KRAFT_TARGET {
        return Err(Error::InvalidCodecStream(
            "Huffman code-length table is incomplete or oversubscribed",
        ));
    }

    syms.sort_unstable();
    let mut codes = [(0u16, 0u8); 256];
    let mut code: u32 = 0;
    let mut prev_len: u8 = 0;
    for (len, sym) in syms {
        code <<= len - prev_len;
        codes[sym as usize] = (code as u16, len);
        code += 1;
        prev_len = len;
    }
    Ok(codes)
}
