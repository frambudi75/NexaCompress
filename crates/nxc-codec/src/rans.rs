//! 32-bit rANS entropy coding over NXC-LZ (CodecId::NxcLzRans = 4).

use nxc_core::{Codec, CodecId, Error, Result};

use crate::lz::NxcLzCodec;

const PROB_BITS: u32 = 12;
const PROB_SCALE: u32 = 1 << PROB_BITS; // 4096
const RANS_L: u32 = 1 << 16;

/// NXC-LZ followed by 32-bit rANS entropy coding.
#[derive(Debug, Clone, Copy, Default)]
pub struct NxcLzRansCodec;

impl Codec for NxcLzRansCodec {
    fn id(&self) -> CodecId {
        CodecId::NxcLzRans
    }

    fn encode(&self, input: &[u8], out: &mut Vec<u8>) -> Result<Vec<u8>> {
        let mut lz_buf = Vec::new();
        NxcLzCodec::encode_with_options(input, true, &mut lz_buf)?;
        let lz_len = u32::try_from(lz_buf.len())
            .map_err(|_| Error::LimitExceeded("LZ intermediate stream exceeds u32"))?;
        rans_encode(&lz_buf, out)?;
        Ok(lz_len.to_le_bytes().to_vec())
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
                "NxcLzRans requires 4-byte lz_len parameter",
            ));
        }
        let lz_len = u32::from_le_bytes(params.try_into().unwrap()) as usize;
        let max_lz = expected_len.saturating_add(expected_len / 4).max(256);
        if lz_len == 0 || lz_len > max_lz {
            return Err(Error::InvalidCodecStream(
                "NxcLzRans lz_len parameter out of bounds",
            ));
        }
        let mut lz_buf = Vec::new();
        rans_decode(payload, lz_len, &mut lz_buf)?;
        NxcLzCodec.decode(&lz_buf, &[], expected_len, out)
    }
}

pub(crate) fn rans_encode(input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    out.clear();
    if input.is_empty() {
        return Err(Error::InvalidCodecStream("cannot rANS-encode empty input"));
    }

    let mut raw_counts = [0u32; 256];
    for &b in input {
        raw_counts[b as usize] += 1;
    }

    let active: Vec<(u8, u32)> = raw_counts
        .iter()
        .enumerate()
        .filter(|&(_, &c)| c > 0)
        .map(|(s, &c)| (s as u8, c))
        .collect();

    if active.len() == 1 {
        out.push(0);
        out.push(active[0].0);
        out.extend_from_slice(&(PROB_SCALE as u16).to_le_bytes());
        return Ok(());
    }

    let freqs = normalize_freqs(&active, input.len() as u64);
    let mut cums = [0u16; 256];
    let mut acc = 0u16;
    for &(sym, _) in &active {
        cums[sym as usize] = acc;
        acc += freqs[sym as usize];
    }

    out.push((active.len() - 1) as u8);
    for &(sym, _) in &active {
        out.push(sym);
        out.extend_from_slice(&freqs[sym as usize].to_le_bytes());
    }

    let mut state = RANS_L;
    let mut words: Vec<u16> = Vec::new();
    for &b in input.iter().rev() {
        let freq = u32::from(freqs[b as usize]);
        let cum = u32::from(cums[b as usize]);
        let x_max = ((RANS_L >> PROB_BITS) << 16) * freq;
        while state >= x_max {
            words.push((state & 0xFFFF) as u16);
            state >>= 16;
        }
        state = ((state / freq) << PROB_BITS) + (state % freq) + cum;
    }

    out.extend_from_slice(&state.to_le_bytes());
    for w in words.into_iter().rev() {
        out.extend_from_slice(&w.to_le_bytes());
    }
    Ok(())
}

pub(crate) fn rans_decode(payload: &[u8], expected_len: usize, out: &mut Vec<u8>) -> Result<()> {
    out.clear();
    if expected_len == 0 || payload.is_empty() {
        return Err(Error::InvalidCodecStream("empty rANS payload"));
    }

    let num_symbols = (payload[0] as usize) + 1;
    let table_bytes = 1 + num_symbols * 3;
    if payload.len() < table_bytes {
        return Err(Error::InvalidCodecStream("truncated rANS frequency table"));
    }

    if num_symbols == 1 {
        let sym = payload[1];
        let freq = u16::from_le_bytes([payload[2], payload[3]]);
        if u32::from(freq) != PROB_SCALE || payload.len() != 4 {
            return Err(Error::InvalidCodecStream(
                "invalid single-symbol rANS header",
            ));
        }
        out.resize(expected_len, sym);
        return Ok(());
    }

    let mut freqs = [0u16; 256];
    let mut cums = [0u16; 256];
    let mut slot_to_sym = [0u8; PROB_SCALE as usize];
    let mut seen = [false; 256];
    let mut sum = 0u32;

    for i in 0..num_symbols {
        let base = 1 + i * 3;
        let sym = payload[base];
        let freq = u16::from_le_bytes([payload[base + 1], payload[base + 2]]);
        if seen[sym as usize] {
            return Err(Error::InvalidCodecStream("duplicate rANS symbol"));
        }
        if freq == 0 || u32::from(freq) >= PROB_SCALE {
            return Err(Error::InvalidCodecStream("invalid rANS symbol frequency"));
        }
        let next_sum = sum + u32::from(freq);
        if next_sum > PROB_SCALE {
            return Err(Error::InvalidCodecStream("rANS frequency sum exceeds 4096"));
        }
        seen[sym as usize] = true;
        freqs[sym as usize] = freq;
        cums[sym as usize] = sum as u16;
        slot_to_sym[sum as usize..next_sum as usize].fill(sym);
        sum = next_sum;
    }
    if sum != PROB_SCALE {
        return Err(Error::InvalidCodecStream("rANS frequency sum != 4096"));
    }

    let mut pos = table_bytes;
    if payload.len() - pos < 4 {
        return Err(Error::InvalidCodecStream("missing rANS initial state"));
    }
    let mut state = u32::from_le_bytes(payload[pos..pos + 4].try_into().unwrap());
    pos += 4;
    if state < RANS_L {
        return Err(Error::InvalidCodecStream("invalid rANS initial state"));
    }

    out.reserve(expected_len);
    for _ in 0..expected_len {
        let slot = (state & (PROB_SCALE - 1)) as usize;
        let sym = slot_to_sym[slot];
        out.push(sym);
        let freq = u32::from(freqs[sym as usize]);
        let cum = u32::from(cums[sym as usize]);
        state = freq * (state >> PROB_BITS) + (slot as u32) - cum;
        while state < RANS_L {
            if payload.len() - pos < 2 {
                return Err(Error::InvalidCodecStream("truncated rANS bitstream"));
            }
            let w = u16::from_le_bytes([payload[pos], payload[pos + 1]]);
            pos += 2;
            state = (state << 16) | u32::from(w);
        }
    }

    if state != RANS_L || pos != payload.len() {
        return Err(Error::InvalidCodecStream(
            "invalid final rANS state or trailing bytes",
        ));
    }
    Ok(())
}

fn normalize_freqs(active: &[(u8, u32)], total: u64) -> [u16; 256] {
    let mut freqs = [0u16; 256];
    let mut sum = 0i32;
    let mut max_sym = active[0].0;
    let mut max_count = 0u32;

    for &(sym, count) in active {
        if count > max_count {
            max_count = count;
            max_sym = sym;
        }
        let scaled = ((u64::from(count) * u64::from(PROB_SCALE)) / total).max(1) as u16;
        freqs[sym as usize] = scaled;
        sum += i32::from(scaled);
    }

    let diff = (PROB_SCALE as i32) - sum;
    if diff > 0 {
        freqs[max_sym as usize] = (i32::from(freqs[max_sym as usize]) + diff) as u16;
    } else if diff < 0 {
        let mut rem = -diff;
        while rem > 0 {
            for &(sym, _) in active {
                if rem == 0 {
                    break;
                }
                if freqs[sym as usize] > 1 {
                    freqs[sym as usize] -= 1;
                    rem -= 1;
                }
            }
        }
    }
    freqs
}
