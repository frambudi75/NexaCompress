//! Run-length encoding (CodecId::Rle = 1).

use nxc_core::{Codec, CodecId, Error, Result};

const MAX_LITERAL: usize = 128;
const MIN_RUN: usize = 3;
const MAX_RUN: usize = 130;

/// PackBits-style byte run-length codec.
#[derive(Debug, Clone, Copy, Default)]
pub struct RleCodec;

impl Codec for RleCodec {
    fn id(&self) -> CodecId {
        CodecId::Rle
    }

    fn encode(&self, input: &[u8], out: &mut Vec<u8>) -> Result<Vec<u8>> {
        out.clear();
        let mut i = 0;
        let mut lit_start = 0;

        while i < input.len() {
            let run_len = count_run(&input[i..]).min(MAX_RUN);
            if run_len >= MIN_RUN {
                flush_literals(&input[lit_start..i], out);
                out.push((128 + (run_len - MIN_RUN)) as u8);
                out.push(input[i]);
                i += run_len;
                lit_start = i;
            } else {
                i += 1;
                if i - lit_start == MAX_LITERAL {
                    flush_literals(&input[lit_start..i], out);
                    lit_start = i;
                }
            }
        }
        flush_literals(&input[lit_start..i], out);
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
            return Err(Error::InvalidCodecStream("RLE does not accept parameters"));
        }
        out.clear();
        let mut pos = 0;

        while pos < payload.len() {
            let ctrl = payload[pos];
            pos += 1;
            if ctrl < 128 {
                let len = (ctrl as usize) + 1;
                if payload.len() - pos < len {
                    return Err(Error::InvalidCodecStream("truncated RLE literal run"));
                }
                if out.len().checked_add(len).is_none_or(|n| n > expected_len) {
                    return Err(Error::InvalidCodecStream("RLE output overrun"));
                }
                out.extend_from_slice(&payload[pos..pos + len]);
                pos += len;
            } else {
                if pos >= payload.len() {
                    return Err(Error::InvalidCodecStream("truncated RLE repeat run"));
                }
                let len = (ctrl as usize) - 128 + MIN_RUN;
                let byte = payload[pos];
                pos += 1;
                if out.len().checked_add(len).is_none_or(|n| n > expected_len) {
                    return Err(Error::InvalidCodecStream("RLE output overrun"));
                }
                out.resize(out.len() + len, byte);
            }
        }

        if out.len() != expected_len {
            return Err(Error::InvalidCodecStream(
                "RLE decoded length does not match expected_len",
            ));
        }
        Ok(())
    }
}

fn count_run(slice: &[u8]) -> usize {
    let first = slice[0];
    slice.iter().take_while(|&&b| b == first).count()
}

fn flush_literals(lits: &[u8], out: &mut Vec<u8>) {
    if !lits.is_empty() {
        out.push((lits.len() - 1) as u8);
        out.extend_from_slice(lits);
    }
}
