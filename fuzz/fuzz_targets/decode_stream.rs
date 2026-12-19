#![no_main]

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use nexacompress::{Compressor, Limits};

fuzz_target!(|data: &[u8]| {
    let limits = Limits {
        max_chunk_size: 64 * 1024,
        max_metadata_size: 4096,
        max_total_output: Some(1024 * 1024),
        memory_budget: 8 * 1024 * 1024,
        max_workers: 1,
    };
    if let Ok(engine) = Compressor::new(limits) {
        let _ = engine.test_reader(Cursor::new(data));
    }
});
