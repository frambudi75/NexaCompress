//! NXC-LZ dictionary codec (CodecId::NxcLz = 2).

use nxc_core::{Codec, CodecId, Error, Result};

const HASH_BITS: usize = 14;
const HASH_SIZE: usize = 1 << HASH_BITS;
const CHAIN_WINDOW: usize = 65_536;
const CHAIN_MASK: usize = CHAIN_WINDOW - 1;
const MIN_MATCH_NEAR: usize = 4;
const MIN_MATCH_FAR: usize = 6;
const MAX_MATCH: usize = 67 + 255;
const MAX_LITERAL: usize = 128;

/// Lossless LZ77 codec with bounded hash-chain matching and strict decoder validation.
#[derive(Debug, Clone, Copy, Default)]
pub struct NxcLzCodec;

impl NxcLzCodec {
    /// Encodes `input` with optional lazy-1 lookahead matching (default chain depth).
    pub fn encode_with_options(input: &[u8], lazy: bool, out: &mut Vec<u8>) -> Result<Vec<u8>> {
        let depth = if lazy { 16 } else { 1 };
        Self::encode_with_depth(input, depth, lazy, out)
    }

    /// Encodes `input` with a bounded `chain_depth` and optional lazy-1 lookahead.
    pub fn encode_with_depth(
        input: &[u8],
        chain_depth: usize,
        lazy: bool,
        out: &mut Vec<u8>,
    ) -> Result<Vec<u8>> {
        out.clear();
        if input.len() < MIN_MATCH_NEAR {
            if !input.is_empty() {
                emit_literals(input, out);
            }
            return Ok(Vec::new());
        }

        let depth = chain_depth.max(1);
        let mut head = vec![u32::MAX; HASH_SIZE];
        let mut prev = vec![u32::MAX; CHAIN_WINDOW];
        let mut i = 0usize;
        let mut lit_start = 0usize;

        while i + MIN_MATCH_NEAR <= input.len() {
            let m = find_best_match(input, i, &head, &prev, depth);
            insert_pos(input, i, &mut head, &mut prev);

            if let Some((dist, len)) = m {
                if lazy && i + 1 + MIN_MATCH_NEAR <= input.len() {
                    // Read-only lookahead so losing probes never corrupt the hash chain.
                    if let Some((_, next_len)) = find_best_match(input, i + 1, &head, &prev, depth)
                    {
                        if next_len > len + 1 {
                            i += 1;
                            if i - lit_start == MAX_LITERAL {
                                flush_literals(&input[lit_start..i], out);
                                lit_start = i;
                            }
                            continue;
                        }
                    }
                }

                flush_literals(&input[lit_start..i], out);
                emit_match(dist, len, out);

                let limit = (i + len).min(input.len() - MIN_MATCH_NEAR + 1);
                for pos in (i + 1)..limit {
                    insert_pos(input, pos, &mut head, &mut prev);
                }

                i += len;
                lit_start = i;
            } else {
                i += 1;
                if i - lit_start == MAX_LITERAL {
                    flush_literals(&input[lit_start..i], out);
                    lit_start = i;
                }
            }
        }

        flush_literals(&input[lit_start..], out);
        Ok(Vec::new())
    }
}

fn insert_pos(input: &[u8], pos: usize, head: &mut [u32], prev: &mut [u32]) {
    let h = hash4(&input[pos..]);
    prev[pos & CHAIN_MASK] = head[h];
    head[h] = pos as u32;
}

fn find_best_match(
    input: &[u8],
    i: usize,
    head: &[u32],
    prev: &[u32],
    max_steps: usize,
) -> Option<(usize, usize)> {
    let h = hash4(&input[i..]);
    let mut cur = head[h];
    let mut best: Option<(usize, usize)> = None;
    let mut best_len = 0usize;
    let max_len = (input.len() - i).min(MAX_MATCH);

    for _ in 0..max_steps {
        if cur == u32::MAX {
            break;
        }
        let p = cur as usize;
        if p >= i {
            break;
        }
        let dist = i - p;
        let min_len = if dist <= 65_536 {
            MIN_MATCH_NEAR
        } else {
            MIN_MATCH_FAR
        };
        if dist > 0 && input.len() - i >= min_len && input[p..].starts_with(&input[i..i + min_len])
        {
            let mut len = min_len;
            while len < max_len && input[p + len] == input[i + len] {
                len += 1;
            }
            if len > best_len {
                best_len = len;
                best = Some((dist, len));
                if len == max_len {
                    break;
                }
            }
        }
        if dist >= CHAIN_WINDOW {
            break;
        }
        cur = prev[p & CHAIN_MASK];
    }
    best
}

impl Codec for NxcLzCodec {
    fn id(&self) -> CodecId {
        CodecId::NxcLz
    }

    fn encode(&self, input: &[u8], out: &mut Vec<u8>) -> Result<Vec<u8>> {
        Self::encode_with_depth(input, 1, false, out)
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
                "NXC-LZ does not accept parameters",
            ));
        }
        out.clear();
        let mut pos = 0usize;

        while pos < payload.len() {
            let tag = payload[pos];
            pos += 1;

            if (tag & 0x80) == 0 {
                let len = (tag as usize) + 1;
                if payload.len() - pos < len {
                    return Err(Error::InvalidCodecStream("truncated NXC-LZ literal run"));
                }
                if out.len().checked_add(len).is_none_or(|n| n > expected_len) {
                    return Err(Error::InvalidCodecStream("NXC-LZ literal output overrun"));
                }
                out.extend_from_slice(&payload[pos..pos + len]);
                pos += len;
            } else {
                let wide_dist = (tag & 0x40) != 0;
                let len_code = tag & 0x3F;
                let match_len = if len_code < 63 {
                    (len_code as usize) + 4
                } else {
                    if pos >= payload.len() {
                        return Err(Error::InvalidCodecStream(
                            "truncated NXC-LZ extended length",
                        ));
                    }
                    let ext = payload[pos] as usize;
                    pos += 1;
                    67 + ext
                };

                let dist_minus_1 = if wide_dist {
                    if payload.len() - pos < 4 {
                        return Err(Error::InvalidCodecStream("truncated NXC-LZ u32 distance"));
                    }
                    let d = u32::from_le_bytes(payload[pos..pos + 4].try_into().unwrap());
                    pos += 4;
                    usize::try_from(d)
                        .map_err(|_| Error::InvalidCodecStream("NXC-LZ distance overflow"))?
                } else {
                    if payload.len() - pos < 2 {
                        return Err(Error::InvalidCodecStream("truncated NXC-LZ u16 distance"));
                    }
                    let d = u16::from_le_bytes(payload[pos..pos + 2].try_into().unwrap());
                    pos += 2;
                    d as usize
                };

                let distance = dist_minus_1
                    .checked_add(1)
                    .ok_or(Error::InvalidCodecStream("NXC-LZ distance overflow"))?;
                if distance > out.len() {
                    return Err(Error::InvalidCodecStream(
                        "NXC-LZ match distance exceeds available history",
                    ));
                }
                if out
                    .len()
                    .checked_add(match_len)
                    .is_none_or(|n| n > expected_len)
                {
                    return Err(Error::InvalidCodecStream("NXC-LZ match output overrun"));
                }

                let src = out.len() - distance;
                for idx in 0..match_len {
                    let b = out[src + idx];
                    out.push(b);
                }
            }
        }

        if out.len() != expected_len {
            return Err(Error::InvalidCodecStream(
                "NXC-LZ decoded length does not match expected_len",
            ));
        }
        Ok(())
    }
}

fn hash4(bytes: &[u8]) -> usize {
    let v = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    ((v.wrapping_mul(2_654_435_761)) >> (32 - HASH_BITS)) as usize
}

fn flush_literals(mut lits: &[u8], out: &mut Vec<u8>) {
    while !lits.is_empty() {
        let n = lits.len().min(MAX_LITERAL);
        emit_literals(&lits[..n], out);
        lits = &lits[n..];
    }
}

fn emit_literals(lits: &[u8], out: &mut Vec<u8>) {
    out.push((lits.len() - 1) as u8);
    out.extend_from_slice(lits);
}

fn emit_match(dist: usize, len: usize, out: &mut Vec<u8>) {
    let wide_flag = if dist > 65_536 { 0x40 } else { 0x00 };
    if len < 67 {
        out.push(0x80 | wide_flag | ((len - 4) as u8));
    } else {
        out.push(0x80 | wide_flag | 63);
        out.push((len - 67) as u8);
    }

    let dist_minus_1 = dist - 1;
    if dist > 65_536 {
        out.extend_from_slice(&(dist_minus_1 as u32).to_le_bytes());
    } else {
        out.extend_from_slice(&(dist_minus_1 as u16).to_le_bytes());
    }
}
