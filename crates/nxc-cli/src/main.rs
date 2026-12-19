//! Command-line interface for NexaCompress.

use std::path::PathBuf;
use std::process::ExitCode;

use nexacompress::{Compressor, Error, Limits, Profile, ResourcePolicy, Result};

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<()> {
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage();
        return Err(Error::MalformedFormat("missing command"));
    };

    let engine = Compressor::new(Limits::default())?;

    match cmd {
        "compress" => {
            let (input, output, profile, limits, chunk_size, write_index) =
                parse_compress_args(&args[1..])?;
            let cs = chunk_size.unwrap_or_else(|| limits.max_chunk_size.min(1024 * 1024));
            let engine = Compressor::with_options(limits, profile, cs, write_index)?;
            let stats = if input.is_dir() {
                engine.compress_dir(&input, &output, None, None)?
            } else {
                engine.compress_file(&input, &output)?
            };
            println!(
                "compressed {} -> {} bytes ({} chunks)",
                stats.total_uncompressed, stats.total_stream_bytes, stats.chunk_count
            );
        }
        "decompress" => {
            let (input, output, as_dir, auto_detect) = parse_decompress_args(&args[1..])?;
            let stats = if auto_detect {
                let is_tar = engine.is_tar_archive(&input).unwrap_or(false);
                if is_tar {
                    engine.decompress_dir(&input, &output, None, None)?
                } else {
                    engine.decompress_file(&input, &output)?
                }
            } else if as_dir {
                engine.decompress_dir(&input, &output, None, None)?
            } else {
                engine.decompress_file(&input, &output)?
            };
            println!(
                "decompressed {} -> {} bytes ({} chunks)",
                stats.total_stream_bytes, stats.total_uncompressed, stats.chunk_count
            );
        }
        "info" => {
            let input = parse_single_arg(&args[1..])?;
            let info = engine.inspect_file(&input)?;
            println!(
                "format: {}.{}\nchunks: {}\nuncompressed: {} bytes\npayload: {} bytes\nmax_chunk_size: {} bytes\ndigest: {}\nindex: {}",
                info.header.format_major,
                info.header.format_minor,
                info.chunk_count,
                info.total_uncompressed,
                info.total_payload_bytes,
                info.header.max_chunk_size,
                info.has_digest,
                info.has_index,
            );
        }
        "test" => {
            let input = parse_single_arg(&args[1..])?;
            let stats = engine.test_file(&input)?;
            println!(
                "ok: {} chunks, {} uncompressed bytes verified",
                stats.chunk_count, stats.total_uncompressed
            );
        }
        "benchmark" => {
            let input = parse_single_arg(&args[1..])?;
            let data = std::fs::read(&input)?;
            let report = nxc_bench::benchmark_bytes(&data, 3)?;
            println!(
                "input: {} bytes  blake3: {}  reps: {}",
                report.input_bytes, report.input_blake3, report.repetitions
            );
            for row in report.rows {
                let ratio = if report.input_bytes == 0 {
                    1.0
                } else {
                    row.compressed_bytes as f64 / report.input_bytes as f64
                };
                println!(
                    "  {:<8?} {:>10} bytes ({:>5.1}%)  enc {:>7.2} MiB/s  dec {:>7.2} MiB/s",
                    row.profile,
                    row.compressed_bytes,
                    ratio * 100.0,
                    nxc_bench::mib_per_sec(report.input_bytes, row.encode_time),
                    nxc_bench::mib_per_sec(report.input_bytes, row.decode_time),
                );
            }
        }
        "-h" | "--help" | "help" => print_usage(),
        _ => {
            print_usage();
            return Err(Error::MalformedFormat("unknown command"));
        }
    }

    Ok(())
}

fn parse_compress_args(
    args: &[String],
) -> Result<(PathBuf, PathBuf, Profile, Limits, Option<u32>, bool)> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut profile = Profile::Balanced;
    let mut policy: Option<ResourcePolicy> = None;
    let mut workers_override: Option<usize> = None;
    let mut memory_override: Option<usize> = None;
    let mut chunk_size: Option<u32> = None;
    let mut write_index = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or(Error::MalformedFormat("missing path after -o"))?;
                output = Some(PathBuf::from(val));
            }
            "--profile" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or(Error::MalformedFormat("missing value after --profile"))?;
                profile = match val.as_str() {
                    "fast" => Profile::Fast,
                    "balanced" => Profile::Balanced,
                    "max" => Profile::Max,
                    _ => return Err(Error::MalformedFormat("profile must be fast|balanced|max")),
                };
            }
            "--policy" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or(Error::MalformedFormat("missing value after --policy"))?;
                policy = Some(match val.as_str() {
                    "low" => ResourcePolicy::Low,
                    "normal" => ResourcePolicy::Normal,
                    "high" => ResourcePolicy::High,
                    _ => return Err(Error::MalformedFormat("policy must be low|normal|high")),
                });
            }
            "--workers" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or(Error::MalformedFormat("missing value after --workers"))?;
                workers_override = Some(
                    val.parse()
                        .map_err(|_| Error::MalformedFormat("invalid --workers value"))?,
                );
            }
            "--memory-limit" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or(Error::MalformedFormat("missing value after --memory-limit"))?;
                memory_override = Some(
                    val.parse()
                        .map_err(|_| Error::MalformedFormat("invalid --memory-limit value"))?,
                );
            }
            "--chunk-size" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or(Error::MalformedFormat("missing value after --chunk-size"))?;
                chunk_size = Some(
                    val.parse()
                        .map_err(|_| Error::MalformedFormat("invalid --chunk-size value"))?,
                );
            }
            "--index" => write_index = true,
            arg if input.is_none() => input = Some(PathBuf::from(arg)),
            _ => return Err(Error::MalformedFormat("unexpected argument")),
        }
        i += 1;
    }
    let mut limits = policy.map(Limits::for_policy).unwrap_or_default();
    if let Some(w) = workers_override {
        limits.max_workers = w;
    }
    if let Some(m) = memory_override {
        limits.memory_budget = m;
    }
    let src = input.ok_or(Error::MalformedFormat("expected: <input> [-o <output>]"))?;
    let dst = output.unwrap_or_else(|| {
        let parent = src.parent().unwrap_or_else(|| std::path::Path::new("."));
        let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("output");
        parent.join(format!("{name}.nxc"))
    });
    Ok((src, dst, profile, limits, chunk_size, write_index))
}

fn parse_decompress_args(args: &[String]) -> Result<(PathBuf, PathBuf, bool, bool)> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut as_dir = false;
    let mut auto_detect = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or(Error::MalformedFormat("missing path after -o"))?;
                output = Some(PathBuf::from(val));
            }
            "--dir" => as_dir = true,
            "--auto" => auto_detect = true,
            arg if input.is_none() => input = Some(PathBuf::from(arg)),
            _ => return Err(Error::MalformedFormat("unexpected argument")),
        }
        i += 1;
    }
    let src = input.ok_or(Error::MalformedFormat(
        "expected: <input> [-o <output|dir>] [--dir|--auto]",
    ))?;
    let dst = output.unwrap_or_else(|| {
        let parent = src.parent().unwrap_or_else(|| std::path::Path::new("."));
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("extracted");
        parent.join(stem)
    });
    Ok((src, dst, as_dir, auto_detect))
}

fn parse_single_arg(args: &[String]) -> Result<PathBuf> {
    if args.len() != 1 {
        return Err(Error::MalformedFormat("expected: <input>"));
    }
    Ok(PathBuf::from(&args[0]))
}

fn print_usage() {
    eprintln!(
        "nxc {}\nUsage:\n  nxc compress <input|dir> -o <output> [--profile fast|balanced|max] [--policy low|normal|high] [--workers N] [--memory-limit BYTES] [--chunk-size BYTES] [--index]\n  nxc decompress <input> -o <output|dir> [--dir]\n  nxc info <input>\n  nxc test <input>\n  nxc benchmark <input>",
        env!("CARGO_PKG_VERSION")
    );
}
