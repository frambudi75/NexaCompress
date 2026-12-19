//! Codec wire-vector, property, and malformed-stream tests.

use nxc_codec::{
    BitShuffleTransform, ByteShuffleTransform, Codec, DeltaTransform, Error, HuffmanCodec,
    NxcLzCodec, NxcLzHuffmanCodec, NxcLzRansCodec, RleCodec, Transform,
};

#[test]
fn documented_test_vectors_match() {
    let mut out = Vec::new();
    RleCodec.encode(b"AAABBBBC", &mut out).unwrap();
    assert_eq!(out, [0x80, 0x41, 0x81, 0x42, 0x00, 0x43]);

    let mut dec = Vec::new();
    RleCodec.decode(&out, &[], 8, &mut dec).unwrap();
    assert_eq!(dec, b"AAABBBBC");

    NxcLzCodec.encode(b"abcdabcd", &mut out).unwrap();
    assert_eq!(out, [0x03, 0x61, 0x62, 0x63, 0x64, 0x80, 0x03, 0x00]);

    NxcLzCodec.decode(&out, &[], 8, &mut dec).unwrap();
    assert_eq!(dec, b"abcdabcd");

    HuffmanCodec.encode(b"AAAA", &mut out).unwrap();
    assert_eq!(out, [0x00, 0x41, 0x00]);
    HuffmanCodec.decode(&out, &[], 4, &mut dec).unwrap();
    assert_eq!(dec, b"AAAA");
}

#[test]
fn overlapping_match_and_far_distance_roundtrip() {
    let mut out = Vec::new();
    let mut dec = Vec::new();

    // Overlapping match: distance=2, length=18
    let overlap_payload = [0x01, b'a', b'b', 0x80 | 14, 0x01, 0x00];
    NxcLzCodec
        .decode(&overlap_payload, &[], 20, &mut dec)
        .unwrap();
    assert_eq!(dec, b"abababababababababab");

    // Distance > 65_536 using u32 match encoding
    let mut far = vec![0x42u8; 70_000];
    for (i, b) in far.iter_mut().enumerate().take(66_000) {
        *b = ((i * 131 + 17) & 0xFF) as u8;
    }
    let pattern = b"FAR_MATCH_TARGET_123456";
    far[10..10 + pattern.len()].copy_from_slice(pattern);
    let end = far.len();
    far[end - pattern.len()..].copy_from_slice(pattern);

    NxcLzCodec.encode(&far, &mut out).unwrap();
    assert!(out.len() < far.len());
    NxcLzCodec.decode(&out, &[], far.len(), &mut dec).unwrap();
    assert_eq!(dec, far);
}

#[test]
fn codecs_roundtrip_varied_and_pseudorandom_inputs() {
    let mut rng = 0x9E37_79B9_7F4A_7C15u64;
    let mut next_u8 = || -> u8 {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng & 0xFF) as u8
    };

    let mut inputs: Vec<Vec<u8>> = vec![
        vec![],
        vec![0xAA],
        vec![0x11; 500],
        (0..4096).map(|i| (i % 13) as u8).collect(),
    ];
    for size in [1, 3, 4, 128, 129, 1024, 4096] {
        inputs.push((0..size).map(|_| next_u8()).collect());
    }

    let mut enc = Vec::new();
    let mut dec = Vec::new();
    for input in &inputs {
        for codec in [
            &RleCodec as &dyn Codec,
            &NxcLzCodec as &dyn Codec,
            &HuffmanCodec as &dyn Codec,
            &NxcLzHuffmanCodec as &dyn Codec,
            &NxcLzRansCodec as &dyn Codec,
        ] {
            if input.is_empty() {
                continue;
            }
            let params = codec.encode(input, &mut enc).unwrap();
            codec.decode(&enc, &params, input.len(), &mut dec).unwrap();
            assert_eq!(&dec, input);
        }
    }
}

#[test]
fn decoders_reject_malformed_and_overrun_streams() {
    let mut dec = Vec::new();

    // RLE: truncated literal, truncated repeat, overrun, short output, params
    assert!(matches!(
        RleCodec.decode(&[0x02, b'a'], &[], 3, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        RleCodec.decode(&[0x80], &[], 3, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        RleCodec.decode(&[0x80, b'a'], &[], 2, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        RleCodec.decode(&[0x00, b'a'], &[], 5, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        RleCodec.decode(&[], &[1], 0, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));

    // NXC-LZ: match with distance > history, truncated match, overrun, short output
    assert!(matches!(
        NxcLzCodec.decode(&[0x80, 0x00, 0x00], &[], 4, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        NxcLzCodec.decode(&[0x00, b'a', 0x80, 0x01, 0x00], &[], 5, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        NxcLzCodec.decode(&[0x80 | 63], &[], 100, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        NxcLzCodec.decode(&[0x00, b'a', 0x80, 0x00, 0x00], &[], 3, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        NxcLzCodec.decode(&[0x00, b'a'], &[], 2, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));

    // Huffman: oversubscribed table, incomplete table, duplicate symbol, non-zero padding
    assert!(matches!(
        HuffmanCodec.decode(&[0x02, b'a', 1, b'b', 1, b'c', 1], &[], 3, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        HuffmanCodec.decode(&[0x01, b'a', 2, b'b', 2], &[], 2, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        HuffmanCodec.decode(&[0x01, b'a', 1, b'a', 1], &[], 2, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        HuffmanCodec.decode(&[0x01, b'a', 1, b'b', 1, 0b0100_0001], &[], 1, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));

    // NxcLzHuffman: out-of-bounds lz_len parameter rejected before decoding
    assert!(matches!(
        NxcLzHuffmanCodec.decode(&[0x00, 0x00, 0x00], &10_000u32.to_le_bytes(), 10, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));

    // NxcLzRans: bad frequency sum & out-of-bounds lz_len
    assert!(matches!(
        NxcLzRansCodec.decode(&[0x00, b'a', 0x01, 0x00], &4u32.to_le_bytes(), 4, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
    assert!(matches!(
        NxcLzRansCodec.decode(&[0x00], &10_000u32.to_le_bytes(), 10, &mut dec),
        Err(Error::InvalidCodecStream(_))
    ));
}

#[test]
fn transforms_roundtrip_with_partial_trailing_elements() {
    let input: Vec<u8> = (0..37u8).map(|i| i.wrapping_mul(3)).collect();
    let mut fwd = Vec::new();
    let mut inv = Vec::new();

    for width in [1u8, 2, 4, 8] {
        DeltaTransform.forward(&input, &[width], &mut fwd).unwrap();
        assert_eq!(fwd.len(), input.len());
        DeltaTransform.inverse(&fwd, &[width], &mut inv).unwrap();
        assert_eq!(inv, input);
    }

    for width in [2u8, 4, 8] {
        for t in [
            &ByteShuffleTransform as &dyn Transform,
            &BitShuffleTransform as &dyn Transform,
        ] {
            t.forward(&input, &[width], &mut fwd).unwrap();
            assert_eq!(fwd.len(), input.len());
            t.inverse(&fwd, &[width], &mut inv).unwrap();
            assert_eq!(inv, input);
        }
    }

    assert!(matches!(
        DeltaTransform.forward(&input, &[3], &mut fwd),
        Err(Error::InvalidCodecStream(_))
    ));
}

#[test]
fn lz_handles_far_hash_collision_at_chunk_tail_without_panic() {
    let mut data = vec![0u8; 1_048_576];
    let mut rng = 0xCAFE_BABE_1234_5678u64;
    for b in &mut data {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        *b = (rng & 0xFF) as u8;
    }
    let mut out = Vec::new();
    let mut dec = Vec::new();
    NxcLzCodec::encode_with_options(&data, true, &mut out).unwrap();
    NxcLzCodec.decode(&out, &[], data.len(), &mut dec).unwrap();
    assert_eq!(dec, data);
}

#[test]
fn lz_hash_chain_beats_or_matches_single_slot_and_roundtrips() {
    let mut data = Vec::new();
    for i in 0..400u32 {
        data.extend_from_slice(format!("row={i};status=ok;region=ap-southeast-1;\n").as_bytes());
    }
    let mut shallow = Vec::new();
    let mut deep = Vec::new();
    NxcLzCodec::encode_with_depth(&data, 1, false, &mut shallow).unwrap();
    NxcLzCodec::encode_with_depth(&data, 16, true, &mut deep).unwrap();
    assert!(deep.len() <= shallow.len());

    let mut dec = Vec::new();
    NxcLzCodec.decode(&deep, &[], data.len(), &mut dec).unwrap();
    assert_eq!(dec, data);
}
