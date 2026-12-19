//! Integration tests for round-trip, truncation, corruption, and limits.

use std::io::Cursor;

use nexacompress::{CancelToken, Compressor, Error, Limits, Profile, ResourcePolicy};

fn small_chunk_engine(max_chunk_size: u32) -> Compressor {
    Compressor::new(Limits {
        max_chunk_size,
        ..Limits::default()
    })
    .unwrap()
}

#[test]
fn roundtrip_empty_tiny_boundary_and_multichunk() {
    let engine = small_chunk_engine(64);
    let cases: [&[u8]; 4] = [b"", b"x", &[0xAB; 64], &[0xCD; 200]];

    for input in cases {
        let mut encoded = Vec::new();
        let w_stats = engine
            .compress_reader(Cursor::new(input), &mut encoded, Some(input.len() as u64))
            .unwrap();
        assert_eq!(w_stats.total_uncompressed, input.len() as u64);

        let mut decoded = Vec::new();
        let r_stats = engine
            .decompress_reader(Cursor::new(&encoded), &mut decoded)
            .unwrap();
        assert_eq!(decoded, input);
        assert_eq!(r_stats, w_stats);

        let info = engine.inspect_reader(Cursor::new(&encoded)).unwrap();
        assert_eq!(info.total_uncompressed, input.len() as u64);
        assert!(info.has_digest);
        assert!(!info.has_index);

        let t_stats = engine.test_reader(Cursor::new(&encoded)).unwrap();
        assert_eq!(t_stats, w_stats);
    }
}

#[test]
fn truncation_at_every_byte_fails_safely() {
    let engine = small_chunk_engine(32);
    let input = b"NexaCompress truncation test across multiple chunks!";
    let mut encoded = Vec::new();
    engine
        .compress_reader(Cursor::new(input), &mut encoded, None)
        .unwrap();

    for len in 0..encoded.len() {
        let mut out = Vec::new();
        let err = engine
            .decompress_reader(Cursor::new(&encoded[..len]), &mut out)
            .unwrap_err();
        assert!(
            matches!(err, Error::Truncated),
            "expected Truncated at len={len}, got {err:?}"
        );
    }
}

#[test]
fn trailing_bytes_after_trailer_are_rejected() {
    let engine = Compressor::default();
    let mut encoded = Vec::new();
    engine
        .compress_reader(Cursor::new(b"abc"), &mut encoded, None)
        .unwrap();
    encoded.push(0x00);

    let mut out = Vec::new();
    let err = engine
        .decompress_reader(Cursor::new(&encoded), &mut out)
        .unwrap_err();
    assert!(matches!(err, Error::MalformedFormat(_)));
}

#[test]
fn single_bit_corruption_at_every_byte_is_detected() {
    let engine = small_chunk_engine(32);
    let input = b"0123456789abcdef0123456789abcdef0123456789";
    let mut encoded = Vec::new();
    engine
        .compress_reader(Cursor::new(input), &mut encoded, Some(input.len() as u64))
        .unwrap();

    for i in 0..encoded.len() {
        let mut mutated = encoded.clone();
        mutated[i] ^= 0x01;
        let mut out = Vec::new();
        assert!(
            engine
                .decompress_reader(Cursor::new(&mutated), &mut out)
                .is_err(),
            "mutation at byte {i} was not detected"
        );
    }
}

#[test]
fn reader_enforces_chunk_and_total_output_limits() {
    let writer_engine = small_chunk_engine(64);
    let input = vec![0x55; 150];
    let mut encoded = Vec::new();
    writer_engine
        .compress_reader(Cursor::new(&input), &mut encoded, None)
        .unwrap();

    // Reject stream whose header max_chunk_size exceeds reader limit.
    let small_chunk_reader = small_chunk_engine(32);
    assert!(matches!(
        small_chunk_reader.test_reader(Cursor::new(&encoded)),
        Err(Error::LimitExceeded(_))
    ));

    // Reject stream whose cumulative output exceeds max_total_output.
    let capped_reader = Compressor::new(Limits {
        max_chunk_size: 64,
        max_total_output: Some(100),
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        capped_reader.test_reader(Cursor::new(&encoded)),
        Err(Error::LimitExceeded(_))
    ));
}

#[test]
fn file_roundtrip_and_atomic_cleanup_on_failure() {
    let dir = std::env::temp_dir().join(format!("nxc_p1_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let src = dir.join("input.bin");
    let nxc = dir.join("output.nxc");
    let restored = dir.join("restored.bin");
    let failed_out = dir.join("should_not_exist.bin");

    let data = b"file roundtrip payload";
    std::fs::write(&src, data).unwrap();

    let engine = Compressor::default();
    engine.compress_file(&src, &nxc).unwrap();
    engine.test_file(&nxc).unwrap();
    engine.decompress_file(&nxc, &restored).unwrap();
    assert_eq!(std::fs::read(&restored).unwrap(), data);

    // Corrupt the archive and verify decompress_file leaves no output or temp file.
    let mut bytes = std::fs::read(&nxc).unwrap();
    bytes[10] ^= 0xFF;
    std::fs::write(&nxc, &bytes).unwrap();
    assert!(engine.decompress_file(&nxc, &failed_out).is_err());
    assert!(!failed_out.exists());

    let leftover_tmps: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(leftover_tmps.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repetitive_data_compresses_and_incompressible_falls_back_to_raw() {
    let engine = Compressor::default();

    let repetitive = b"server-01 status=ok; ".repeat(200);
    let mut compressed = Vec::new();
    let stats = engine
        .compress_reader(Cursor::new(&repetitive), &mut compressed, None)
        .unwrap();
    assert!(stats.total_stream_bytes < repetitive.len() as u64);

    let mut restored = Vec::new();
    engine
        .decompress_reader(Cursor::new(&compressed), &mut restored)
        .unwrap();
    assert_eq!(restored, repetitive);

    // High-entropy pseudo-random input must fall back to RAW (never expand payload).
    let mut rng = 0x1234_5678_9ABC_DEF0u64;
    let random: Vec<u8> = (0..1024)
        .map(|_| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng & 0xFF) as u8
        })
        .collect();

    let mut rand_encoded = Vec::new();
    engine
        .compress_reader(Cursor::new(&random), &mut rand_encoded, None)
        .unwrap();
    let info = engine.inspect_reader(Cursor::new(&rand_encoded)).unwrap();
    assert_eq!(info.total_payload_bytes, random.len() as u64);

    let mut rand_restored = Vec::new();
    engine
        .decompress_reader(Cursor::new(&rand_encoded), &mut rand_restored)
        .unwrap();
    assert_eq!(rand_restored, random);
}

#[test]
fn profiles_are_deterministic_and_roundtrip() {
    let data = b"{\"user\":\"alice\",\"role\":\"admin\",\"active\":true}\n".repeat(120);
    for profile in [Profile::Fast, Profile::Balanced, Profile::Max] {
        let engine = Compressor::with_profile(Limits::default(), profile).unwrap();
        let mut out1 = Vec::new();
        let mut out2 = Vec::new();
        engine
            .compress_reader(Cursor::new(&data), &mut out1, None)
            .unwrap();
        engine
            .compress_reader(Cursor::new(&data), &mut out2, None)
            .unwrap();
        assert_eq!(out1, out2);

        let mut restored = Vec::new();
        engine
            .decompress_reader(Cursor::new(&out1), &mut restored)
            .unwrap();
        assert_eq!(restored, data);
    }
}

#[test]
fn parallel_matches_sequential_byte_for_byte() {
    let input: Vec<u8> = (0..10_000).map(|i| ((i * 37) % 251) as u8).collect();

    let seq_engine = Compressor::with_options(
        Limits {
            max_workers: 1,
            ..Limits::default()
        },
        Profile::Balanced,
        512,
        false,
    )
    .unwrap();

    let par_engine = Compressor::with_options(
        Limits {
            max_workers: 4,
            ..Limits::default()
        },
        Profile::Balanced,
        512,
        false,
    )
    .unwrap();

    let mut seq_out = Vec::new();
    let mut par_out = Vec::new();
    seq_engine
        .compress_reader(Cursor::new(&input), &mut seq_out, None)
        .unwrap();
    par_engine
        .compress_reader(Cursor::new(&input), &mut par_out, None)
        .unwrap();
    assert_eq!(seq_out, par_out);

    let mut restored = Vec::new();
    par_engine
        .decompress_reader(Cursor::new(&par_out), &mut restored)
        .unwrap();
    assert_eq!(restored, input);
}

#[test]
fn memory_budget_scales_workers_and_rejects_insufficient_budget() {
    let tight = Compressor::with_options(
        Limits {
            max_workers: 8,
            memory_budget: 2 * 1024 * 1024,
            ..Limits::default()
        },
        Profile::Fast,
        256 * 1024,
        false,
    )
    .unwrap();
    let (workers, queue_cap) = tight.plan_pipeline().unwrap();
    assert!(workers < 8);
    assert!(workers >= 1);
    assert!(queue_cap >= 1);

    let impossible = Compressor::with_options(
        Limits {
            memory_budget: 64 * 1024,
            ..Limits::default()
        },
        Profile::Fast,
        1024 * 1024,
        false,
    )
    .unwrap();
    assert!(matches!(
        impossible.plan_pipeline(),
        Err(Error::LimitExceeded(_))
    ));

    let low_limits = Limits::for_policy(ResourcePolicy::Low);
    assert_eq!(low_limits.max_workers, 1);
}

#[test]
fn cancel_token_aborts_compression_cleanly() {
    let engine = small_chunk_engine(64);
    let cancel = CancelToken::new();
    cancel.cancel();

    let mut out = Vec::new();
    let err = engine
        .compress_reader_with_cancel(Cursor::new(b"hello world"), &mut out, None, Some(&cancel))
        .unwrap_err();
    assert!(matches!(err, Error::Cancelled));
}

#[test]
fn index_enables_seekable_chunk_extraction() {
    let engine = Compressor::with_options(Limits::default(), Profile::Balanced, 64, true).unwrap();
    let mut input = Vec::new();
    for i in 0..4u8 {
        input.extend(std::iter::repeat_n(b'A' + i, 64));
    }

    let mut archive = Vec::new();
    engine
        .compress_reader(Cursor::new(&input), &mut archive, Some(input.len() as u64))
        .unwrap();

    let info = engine.inspect_reader(Cursor::new(&archive)).unwrap();
    assert!(info.has_index);
    assert_eq!(info.chunk_count, 4);

    let chunk2 = engine.extract_chunk(Cursor::new(&archive), 2).unwrap();
    assert_eq!(chunk2, vec![b'C'; 64]);
}

#[test]
fn max_profile_handles_numeric_counters_end_to_end() {
    let mut counters = Vec::new();
    for i in 0..512u32 {
        counters.extend_from_slice(&(i * 1000 + 7).to_le_bytes());
    }
    let engine = Compressor::with_profile(Limits::default(), Profile::Max).unwrap();
    let mut archive = Vec::new();
    let stats = engine
        .compress_reader(Cursor::new(&counters), &mut archive, None)
        .unwrap();
    assert!(stats.total_stream_bytes < counters.len() as u64);

    let mut restored = Vec::new();
    engine
        .decompress_reader(Cursor::new(&archive), &mut restored)
        .unwrap();
    assert_eq!(restored, counters);
}

#[test]
fn folder_compress_and_decompress_roundtrip_and_blocks_traversal() {
    let base = std::env::temp_dir().join(format!("nxc_dir_test_{}", std::process::id()));
    let src = base.join("src");
    let sub = src.join("sub");
    let dst = base.join("out");
    let archive = base.join("bundle.tar.nxc");

    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(src.join("a.txt"), b"hello folder\n".repeat(30)).unwrap();
    std::fs::write(sub.join("b.bin"), [0x5Au8; 100]).unwrap();

    let engine = Compressor::default();
    engine.compress_dir(&src, &archive, None, None).unwrap();

    let entries = engine.list_dir_entries(&archive).unwrap();
    assert!(entries.iter().any(|e| !e.is_dir && e.path == "a.txt"));
    assert!(
        entries
            .iter()
            .any(|e| !e.is_dir && e.path == "sub/b.bin" && e.size == 100)
    );
    let single_out = base.join("single_b.bin");
    engine
        .extract_dir_entry(&archive, "sub/b.bin", &single_out)
        .unwrap();
    assert_eq!(std::fs::read(&single_out).unwrap(), [0x5Au8; 100]);

    engine.decompress_dir(&archive, &dst, None, None).unwrap();

    assert_eq!(
        std::fs::read(dst.join("a.txt")).unwrap(),
        b"hello folder\n".repeat(30)
    );
    assert_eq!(
        std::fs::read(dst.join("sub").join("b.bin")).unwrap(),
        [0x5Au8; 100]
    );

    // Craft a tar stream containing a `../escape.txt` entry and verify it is rejected.
    let mut evil_tar = vec![0u8; 1024 + 512];
    let name = b"../escape.txt";
    evil_tar[..name.len()].copy_from_slice(name);
    evil_tar[100..108].copy_from_slice(b"0000644\0");
    evil_tar[108..116].copy_from_slice(b"0000000\0");
    evil_tar[116..124].copy_from_slice(b"0000000\0");
    evil_tar[124..136].copy_from_slice(b"00000000000\0");
    evil_tar[136..148].copy_from_slice(b"00000000000\0");
    evil_tar[148..156].copy_from_slice(b"        ");
    evil_tar[156] = b'0';
    evil_tar[257..263].copy_from_slice(b"ustar\0");
    evil_tar[263..265].copy_from_slice(b"00");
    let csum: u32 = evil_tar[..512].iter().map(|&b| u32::from(b)).sum();
    evil_tar[148..156].copy_from_slice(format!("{csum:06o}\0 ").as_bytes());

    let evil_nxc = base.join("evil.tar.nxc");
    let mut buf = Vec::new();
    engine
        .compress_reader(Cursor::new(&evil_tar), &mut buf, None)
        .unwrap();
    std::fs::write(&evil_nxc, buf).unwrap();
    assert!(matches!(
        engine.decompress_dir(&evil_nxc, &base.join("evil_out"), None, None),
        Err(Error::MalformedFormat(_))
    ));
    assert!(!base.join("escape.txt").exists());

    let _ = std::fs::remove_dir_all(&base);
}
