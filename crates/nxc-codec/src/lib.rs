//! Compression codecs, reversible transforms, and analyzer for NexaCompress.

#![forbid(unsafe_code)]

mod analyzer;
mod huffman;
mod lz;
mod rans;
mod rle;
mod transforms;

pub use analyzer::{ChunkFeatures, analyze_sample, select_best_codec, select_best_pipeline};
pub use huffman::{HuffmanCodec, NxcLzHuffmanCodec};
pub use lz::NxcLzCodec;
pub use nxc_core::{Codec, CodecId, Error, Profile, Result, Transform, TransformId};
pub use rans::NxcLzRansCodec;
pub use rle::RleCodec;
pub use transforms::{
    BitShuffleTransform, ByteShuffleTransform, DeltaTransform, inverse_transform_with_id,
};

/// RAW codec: stores transformed chunk bytes verbatim.
#[derive(Debug, Clone, Copy, Default)]
pub struct RawCodec;

impl Codec for RawCodec {
    fn id(&self) -> CodecId {
        CodecId::Raw
    }

    fn encode(&self, input: &[u8], out: &mut Vec<u8>) -> Result<Vec<u8>> {
        out.clear();
        out.extend_from_slice(input);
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
            return Err(Error::InvalidCodecStream("RAW does not accept parameters"));
        }
        if payload.len() != expected_len {
            return Err(Error::InvalidCodecStream(
                "RAW payload length does not match uncompressed_len",
            ));
        }
        out.clear();
        out.extend_from_slice(payload);
        Ok(())
    }
}

/// Decodes a chunk payload for the given `codec_id`.
pub fn decode_with_id(
    codec_id: CodecId,
    payload: &[u8],
    params: &[u8],
    expected_len: usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    match codec_id {
        CodecId::Raw => RawCodec.decode(payload, params, expected_len, out),
        CodecId::Rle => RleCodec.decode(payload, params, expected_len, out),
        CodecId::NxcLz => NxcLzCodec.decode(payload, params, expected_len, out),
        CodecId::NxcLzHuffman => NxcLzHuffmanCodec.decode(payload, params, expected_len, out),
        CodecId::NxcLzRans => NxcLzRansCodec.decode(payload, params, expected_len, out),
        CodecId::Huffman => HuffmanCodec.decode(payload, params, expected_len, out),
    }
}
