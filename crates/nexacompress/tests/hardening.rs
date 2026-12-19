//! Golden codec/transform coverage, decompression-bomb guards, and adversarial input tests.

use std::io::Cursor;

use nexacompress::{Codec, CodecId, Compressor, Error, Limits, StreamWriter, TransformId};
use nxc_codec::{
    BitShuffleTransform, ByteShuffleTransform, DeltaTransform, HuffmanCodec, NxcLzCodec,
    NxcLzHuffmanCodec, NxcLzRansCodec, RawCodec, RleCodec, Transform,
};

#[test]
fn golden_all_codecs_and_transforms_roundtrip_through_container() {
    let input: Vec<u8> = b"0000111122223333server-01 status=ok; ".repeat(12);

    let codecs: [&dyn Codec; 6] = [
        &RawCodec,
        &RleCodec,
        &NxcLzCodec,
        &NxcLzHuffmanCodec,
        &NxcLzRansCodec,
        &HuffmanCodec,
    ];
    let transforms: [(Option<&dyn Transform>, TransformId, &[u8]); 4] = [
        (None, TransformId::None, &[]),
        (Some(&DeltaTransform), TransformId::Delta, &[4]),
        (Some(&ByteShuffleTransform), TransformId::ByteShuffle, &[4]),
        (Some(&BitShuffleTransform), TransformId::BitShuffle, &[4]),
    ];

    let engine = Compressor::default();
    for codec in codecs {
        for &(t_opt, t_id, t_params) in &transforms {
            let mut transformed = Vec::new();
            if let Some(t) = t_opt {
                t.forward(&input, t_params, &mut transformed).unwrap();
            } else {
                transformed.extend_from_slice(&input);
            }

            let mut payload = Vec::new();
            let c_params = codec.encode(&transformed, &mut payload).unwrap();
            // Skip non-RAW codecs only if this particular transform+codec didn't shrink input.
            if codec.id() != CodecId::Raw && payload.len() >= input.len() {
                continue;
            }

            let mut archive = Vec::new();
            let mut writer =
                StreamWriter::new(&mut archive, 64 * 1024, Some(input.len() as u64), true).unwrap();
            writer
                .write_chunk(codec.id(), t_id, &c_params, t_params, &payload, &input)
                .unwrap();
            writer.finish().unwrap();

            let mut restored = Vec::new();
            engine
                .decompress_reader(Cursor::new(&archive), &mut restored)
                .unwrap();
            assert_eq!(restored, input);
        }
    }
}

#[test]
fn decompression_bomb_header_is_rejected_before_allocation() {
    let mut hdr = [0u8; 32];
    hdr[0..4].copy_from_slice(&nxc_format::MAGIC);
    hdr[4..6].copy_from_slice(&nxc_format::FORMAT_MAJOR.to_le_bytes());
    hdr[12..20].copy_from_slice(&u64::MAX.to_le_bytes());
    hdr[20..24].copy_from_slice(&(64 * 1024 * 1024u32).to_le_bytes());
    let crc = crc32c::crc32c(&hdr[0..28]);
    hdr[28..32].copy_from_slice(&crc.to_le_bytes());

    let bounded = Compressor::new(Limits {
        max_chunk_size: 4096,
        max_total_output: Some(64 * 1024),
        ..Limits::default()
    })
    .unwrap();

    assert!(matches!(
        bounded.test_reader(Cursor::new(&hdr)),
        Err(Error::LimitExceeded(_))
    ));
}

#[test]
fn adversarial_random_and_mutated_streams_never_panic() {
    let engine = Compressor::new(Limits {
        max_chunk_size: 4096,
        max_metadata_size: 4096,
        max_total_output: Some(64 * 1024),
        memory_budget: 2 * 1024 * 1024,
        max_workers: 1,
    })
    .unwrap();

    let mut seed = 0xDEAD_BEEF_CAFE_BABEu64;
    let mut next_byte = || -> u8 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed & 0xFF) as u8
    };

    for i in 0..500 {
        let len = (i * 17) % 256;
        let mut buf: Vec<u8> = (0..len).map(|_| next_byte()).collect();
        if i % 3 == 0 && buf.len() >= 4 {
            buf[0..4].copy_from_slice(&nxc_format::MAGIC);
        }
        assert!(engine.test_reader(Cursor::new(&buf)).is_err());
    }
}
