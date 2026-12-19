//! Reversible length-preserving transforms (Delta, ByteShuffle, BitShuffle).

use nxc_core::{Error, Result, Transform, TransformId};

/// Modular integer delta transform (`TransformId::Delta = 1`, width in `{1, 2, 4, 8}`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DeltaTransform;

/// Fixed-width byte-plane shuffle (`TransformId::ByteShuffle = 2`, width in `{2, 4, 8}`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ByteShuffleTransform;

/// Fixed-width bit-plane shuffle (`TransformId::BitShuffle = 3`, width in `{2, 4, 8}`).
#[derive(Debug, Clone, Copy, Default)]
pub struct BitShuffleTransform;

impl Transform for DeltaTransform {
    fn id(&self) -> TransformId {
        TransformId::Delta
    }

    fn forward(&self, input: &[u8], params: &[u8], out: &mut Vec<u8>) -> Result<()> {
        let width = parse_width(params, &[1, 2, 4, 8])?;
        out.clear();
        out.resize(input.len(), 0);
        let full = (input.len() / width) * width;
        if full > 0 {
            match width {
                1 => {
                    out[0] = input[0];
                    for i in 1..full {
                        out[i] = input[i].wrapping_sub(input[i - 1]);
                    }
                }
                2 => delta_forward::<2>(&input[..full], &mut out[..full]),
                4 => delta_forward::<4>(&input[..full], &mut out[..full]),
                8 => delta_forward::<8>(&input[..full], &mut out[..full]),
                _ => unreachable!(),
            }
        }
        out[full..].copy_from_slice(&input[full..]);
        Ok(())
    }

    fn inverse(&self, input: &[u8], params: &[u8], out: &mut Vec<u8>) -> Result<()> {
        let width = parse_width(params, &[1, 2, 4, 8])?;
        out.clear();
        out.resize(input.len(), 0);
        let full = (input.len() / width) * width;
        if full > 0 {
            match width {
                1 => {
                    out[0] = input[0];
                    for i in 1..full {
                        out[i] = out[i - 1].wrapping_add(input[i]);
                    }
                }
                2 => delta_inverse::<2>(&input[..full], &mut out[..full]),
                4 => delta_inverse::<4>(&input[..full], &mut out[..full]),
                8 => delta_inverse::<8>(&input[..full], &mut out[..full]),
                _ => unreachable!(),
            }
        }
        out[full..].copy_from_slice(&input[full..]);
        Ok(())
    }
}

impl Transform for ByteShuffleTransform {
    fn id(&self) -> TransformId {
        TransformId::ByteShuffle
    }

    fn forward(&self, input: &[u8], params: &[u8], out: &mut Vec<u8>) -> Result<()> {
        let width = parse_width(params, &[2, 4, 8])?;
        out.clear();
        out.resize(input.len(), 0);
        let count = input.len() / width;
        let full = count * width;
        for i in 0..count {
            for k in 0..width {
                out[k * count + i] = input[i * width + k];
            }
        }
        out[full..].copy_from_slice(&input[full..]);
        Ok(())
    }

    fn inverse(&self, input: &[u8], params: &[u8], out: &mut Vec<u8>) -> Result<()> {
        let width = parse_width(params, &[2, 4, 8])?;
        out.clear();
        out.resize(input.len(), 0);
        let count = input.len() / width;
        let full = count * width;
        for i in 0..count {
            for k in 0..width {
                out[i * width + k] = input[k * count + i];
            }
        }
        out[full..].copy_from_slice(&input[full..]);
        Ok(())
    }
}

impl Transform for BitShuffleTransform {
    fn id(&self) -> TransformId {
        TransformId::BitShuffle
    }

    fn forward(&self, input: &[u8], params: &[u8], out: &mut Vec<u8>) -> Result<()> {
        let width = parse_width(params, &[2, 4, 8])?;
        out.clear();
        out.resize(input.len(), 0);
        let count = input.len() / width;
        let full = count * width;
        let bits_per_elem = width * 8;
        for i in 0..count {
            for b in 0..bits_per_elem {
                let in_bit = (input[i * width + b / 8] >> (b % 8)) & 1;
                let out_bit_idx = b * count + i;
                out[out_bit_idx / 8] |= in_bit << (out_bit_idx % 8);
            }
        }
        out[full..].copy_from_slice(&input[full..]);
        Ok(())
    }

    fn inverse(&self, input: &[u8], params: &[u8], out: &mut Vec<u8>) -> Result<()> {
        let width = parse_width(params, &[2, 4, 8])?;
        out.clear();
        out.resize(input.len(), 0);
        let count = input.len() / width;
        let full = count * width;
        let bits_per_elem = width * 8;
        for i in 0..count {
            for b in 0..bits_per_elem {
                let in_bit_idx = b * count + i;
                let bit = (input[in_bit_idx / 8] >> (in_bit_idx % 8)) & 1;
                out[i * width + b / 8] |= bit << (b % 8);
            }
        }
        out[full..].copy_from_slice(&input[full..]);
        Ok(())
    }
}

/// Applies the inverse transform identified by `transform_id`.
pub fn inverse_transform_with_id(
    transform_id: TransformId,
    input: &[u8],
    params: &[u8],
    out: &mut Vec<u8>,
) -> Result<()> {
    match transform_id {
        TransformId::None => {
            if !params.is_empty() {
                return Err(Error::InvalidCodecStream(
                    "None transform does not accept parameters",
                ));
            }
            out.clear();
            out.extend_from_slice(input);
            Ok(())
        }
        TransformId::Delta => DeltaTransform.inverse(input, params, out),
        TransformId::ByteShuffle => ByteShuffleTransform.inverse(input, params, out),
        TransformId::BitShuffle => BitShuffleTransform.inverse(input, params, out),
    }
}

fn parse_width(params: &[u8], allowed: &[usize]) -> Result<usize> {
    if params.len() != 1 || !allowed.contains(&(params[0] as usize)) {
        return Err(Error::InvalidCodecStream(
            "invalid transform width parameter",
        ));
    }
    Ok(params[0] as usize)
}

fn delta_forward<const W: usize>(input: &[u8], out: &mut [u8]) {
    out[..W].copy_from_slice(&input[..W]);
    let mut prev = read_le_u64::<W>(&input[..W]);
    for (src, dst) in input.chunks_exact(W).zip(out.chunks_exact_mut(W)).skip(1) {
        let cur = read_le_u64::<W>(src);
        write_le_u64::<W>(dst, cur.wrapping_sub(prev));
        prev = cur;
    }
}

fn delta_inverse<const W: usize>(input: &[u8], out: &mut [u8]) {
    out[..W].copy_from_slice(&input[..W]);
    let mut prev = read_le_u64::<W>(&input[..W]);
    for (src, dst) in input.chunks_exact(W).zip(out.chunks_exact_mut(W)).skip(1) {
        let cur = prev.wrapping_add(read_le_u64::<W>(src));
        write_le_u64::<W>(dst, cur);
        prev = cur;
    }
}

fn read_le_u64<const W: usize>(src: &[u8]) -> u64 {
    let mut buf = [0u8; 8];
    buf[..W].copy_from_slice(src);
    u64::from_le_bytes(buf)
}

fn write_le_u64<const W: usize>(dst: &mut [u8], val: u64) {
    dst.copy_from_slice(&val.to_le_bytes()[..W]);
}
