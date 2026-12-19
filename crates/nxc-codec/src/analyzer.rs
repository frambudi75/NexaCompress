//! Bounded chunk analyzer and adaptive codec selector.

use nxc_core::{Codec, CodecId, Profile, Result, Transform, TransformId};

use crate::{
    ByteShuffleTransform, DeltaTransform, HuffmanCodec, NxcLzCodec, NxcLzHuffmanCodec,
    NxcLzRansCodec, RawCodec, RleCodec,
};

const SAMPLE_LIMIT: usize = 16 * 1024;

/// Lightweight summary of a chunk's statistical properties.
#[derive(Debug, Clone, Copy)]
pub struct ChunkFeatures {
    /// Order-0 Shannon entropy estimate in bits per byte (`0.0 ..= 8.0`).
    pub entropy: f32,
    /// Fraction of adjacent byte pairs that are equal (`0.0 ..= 1.0`).
    pub run_ratio: f32,
    /// Heuristic indicating the sample is likely already compressed or random.
    pub likely_incompressible: bool,
}

/// Computes bounded, deterministic features over at most the first 16 KiB of `chunk`.
pub fn analyze_sample(chunk: &[u8]) -> ChunkFeatures {
    let sample = &chunk[..chunk.len().min(SAMPLE_LIMIT)];
    if sample.is_empty() {
        return ChunkFeatures {
            entropy: 0.0,
            run_ratio: 0.0,
            likely_incompressible: false,
        };
    }

    let mut counts = [0u32; 256];
    let mut runs = 0usize;
    let mut prev = sample[0];
    for &b in sample {
        counts[b as usize] += 1;
        if b == prev {
            runs += 1;
        }
        prev = b;
    }

    let n = sample.len() as f32;
    let mut entropy = 0.0f32;
    for &c in &counts {
        if c > 0 {
            let p = c as f32 / n;
            entropy -= p * p.log2();
        }
    }

    let run_ratio = runs.saturating_sub(1) as f32 / n;
    let likely_incompressible = sample.len() >= 256 && entropy > 7.90 && run_ratio < 0.02;

    ChunkFeatures {
        entropy,
        run_ratio,
        likely_incompressible,
    }
}

/// Selects the smallest-output codec for `chunk` allowed by `profile`, falling back to RAW.
pub fn select_best_codec(
    chunk: &[u8],
    profile: Profile,
    best_payload: &mut Vec<u8>,
) -> Result<(CodecId, Vec<u8>)> {
    let features = analyze_sample(chunk);

    let mut best_codec = CodecId::Raw;
    let mut best_params = RawCodec.encode(chunk, best_payload)?;

    if features.likely_incompressible && profile != Profile::Max {
        return Ok((best_codec, best_params));
    }

    let candidates: &[&dyn Codec] = match profile {
        Profile::Fast => {
            if features.run_ratio > 0.25 {
                &[&RleCodec, &NxcLzCodec]
            } else {
                &[&NxcLzCodec]
            }
        }
        Profile::Balanced => {
            if features.run_ratio > 0.05 {
                &[&RleCodec, &NxcLzCodec, &HuffmanCodec, &NxcLzHuffmanCodec]
            } else {
                &[&NxcLzCodec, &HuffmanCodec, &NxcLzHuffmanCodec]
            }
        }
        Profile::Max => &[
            &RleCodec,
            &NxcLzCodec,
            &HuffmanCodec,
            &NxcLzHuffmanCodec,
            &NxcLzRansCodec,
        ],
    };

    let mut cand_payload = Vec::new();
    for &codec in candidates {
        let params = codec.encode(chunk, &mut cand_payload)?;
        let cand_total = cand_payload.len() + params.len();
        let best_total = best_payload.len() + best_params.len();
        if cand_payload.len() < chunk.len() && cand_total < best_total {
            best_codec = codec.id();
            best_params = params;
            std::mem::swap(best_payload, &mut cand_payload);
        }
    }

    Ok((best_codec, best_params))
}

/// Selected `(transform_id, transform_params, codec_id, codec_params)` for a chunk.
pub type PipelineChoice = (TransformId, Vec<u8>, CodecId, Vec<u8>);

/// Selects the best `(transform, codec)` pipeline for `chunk`, falling back to `(None, RAW)`.
pub fn select_best_pipeline(
    chunk: &[u8],
    profile: Profile,
    best_payload: &mut Vec<u8>,
) -> Result<PipelineChoice> {
    let (mut best_codec, mut best_cparams) = select_best_codec(chunk, profile, best_payload)?;
    let mut best_transform = TransformId::None;
    let mut best_tparams = Vec::new();

    if profile != Profile::Max || chunk.len() < 64 {
        return Ok((best_transform, best_tparams, best_codec, best_cparams));
    }

    let features = analyze_sample(chunk);
    if features.entropy > 7.95 && features.run_ratio < 0.02 {
        return Ok((best_transform, best_tparams, best_codec, best_cparams));
    }

    let mut transformed = Vec::new();
    let mut cand_payload = Vec::new();
    let transforms: &[(&dyn Transform, &[u8])] =
        &[(&DeltaTransform, &[4]), (&ByteShuffleTransform, &[4])];

    for &(t, tparams) in transforms {
        t.forward(chunk, tparams, &mut transformed)?;
        let cparams =
            NxcLzHuffmanCodec::encode_with_options(&transformed, 16, true, &mut cand_payload)?;
        let cand_total = cand_payload.len() + cparams.len() + tparams.len();
        let best_total = best_payload.len() + best_cparams.len() + best_tparams.len();
        if cand_payload.len() < chunk.len() && cand_total < best_total {
            best_transform = t.id();
            best_tparams = tparams.to_vec();
            best_codec = CodecId::NxcLzHuffman;
            best_cparams = cparams;
            std::mem::swap(best_payload, &mut cand_payload);
        }
    }

    // Also try deep LZ+Huffman without transform in Max profile.
    let cparams = NxcLzHuffmanCodec::encode_with_options(chunk, 16, true, &mut cand_payload)?;
    let cand_total = cand_payload.len() + cparams.len();
    let best_total = best_payload.len() + best_cparams.len() + best_tparams.len();
    if cand_payload.len() < chunk.len() && cand_total < best_total {
        best_transform = TransformId::None;
        best_tparams.clear();
        best_codec = CodecId::NxcLzHuffman;
        best_cparams = cparams;
        std::mem::swap(best_payload, &mut cand_payload);
    }

    Ok((best_transform, best_tparams, best_codec, best_cparams))
}
