//! Reproducible benchmark harness for NexaCompress.

use std::io::Cursor;
use std::time::{Duration, Instant};

use nexacompress::{Compressor, Limits, Profile, Result};

/// Benchmark result for a single profile run.
#[derive(Debug, Clone)]
pub struct BenchRow {
    /// Profile tested.
    pub profile: Profile,
    /// Compressed container bytes.
    pub compressed_bytes: usize,
    /// Median encode time.
    pub encode_time: Duration,
    /// Median decode time.
    pub decode_time: Duration,
}

/// Complete benchmark report for a dataset.
#[derive(Debug, Clone)]
pub struct BenchReport {
    /// Input byte length.
    pub input_bytes: usize,
    /// BLAKE3-256 hex digest of the input.
    pub input_blake3: String,
    /// Number of repetitions per profile.
    pub repetitions: usize,
    /// Results per profile.
    pub rows: Vec<BenchRow>,
}

/// Benchmarks `Fast`, `Balanced`, and `Max` profiles on `input`.
pub fn benchmark_bytes(input: &[u8], repetitions: usize) -> Result<BenchReport> {
    let reps = repetitions.max(1);
    let input_blake3 = blake3::hash(input).to_hex().to_string();
    let mut rows = Vec::new();

    for profile in [Profile::Fast, Profile::Balanced, Profile::Max] {
        let engine = Compressor::with_profile(Limits::default(), profile)?;
        let mut enc_times = Vec::with_capacity(reps);
        let mut dec_times = Vec::with_capacity(reps);
        let mut compressed = Vec::new();
        let mut restored = Vec::with_capacity(input.len());

        for _ in 0..reps {
            compressed.clear();
            let t0 = Instant::now();
            engine.compress_reader(
                Cursor::new(input),
                &mut compressed,
                Some(input.len() as u64),
            )?;
            enc_times.push(t0.elapsed());

            restored.clear();
            let t1 = Instant::now();
            engine.decompress_reader(Cursor::new(&compressed), &mut restored)?;
            dec_times.push(t1.elapsed());

            debug_assert_eq!(restored, input);
        }

        enc_times.sort_unstable();
        dec_times.sort_unstable();
        rows.push(BenchRow {
            profile,
            compressed_bytes: compressed.len(),
            encode_time: enc_times[reps / 2],
            decode_time: dec_times[reps / 2],
        });
    }

    Ok(BenchReport {
        input_bytes: input.len(),
        input_blake3,
        repetitions: reps,
        rows,
    })
}

/// Computes throughput in MiB/s (`0.0` if `elapsed` is zero).
pub fn mib_per_sec(bytes: usize, elapsed: Duration) -> f64 {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.0 {
        0.0
    } else {
        (bytes as f64 / (1024.0 * 1024.0)) / secs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benchmark_bytes_runs_all_profiles() {
        let data = b"nexacompress benchmark sample ".repeat(64);
        let report = benchmark_bytes(&data, 2).unwrap();
        assert_eq!(report.input_bytes, data.len());
        assert_eq!(report.rows.len(), 3);
        for row in &report.rows {
            assert!(row.compressed_bytes < data.len());
        }
    }
}
