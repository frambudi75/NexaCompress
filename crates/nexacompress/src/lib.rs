//! Public library interface for NexaCompress.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

mod archive;

pub use archive::ArchiveEntry;
use nxc_codec::{decode_with_id, inverse_transform_with_id, select_best_pipeline};
pub use nxc_core::{
    CancelToken, Codec, CodecId, Error, Limits, Profile, ResourcePolicy, Result, TransformId,
};
pub use nxc_format::{
    IndexEntry, StreamInfo, StreamReader, StreamStats, StreamWriter, read_chunk_at, read_index,
};

const DEFAULT_CHUNK_SIZE: u32 = 1024 * 1024;
const CODEC_STATE_ESTIMATE: usize = 256 * 1024;

/// High-level compression and decompression engine bound to explicit [`Limits`].
#[derive(Debug, Clone, Copy)]
pub struct Compressor {
    limits: Limits,
    profile: Profile,
    chunk_size: u32,
    write_index: bool,
}

impl Default for Compressor {
    fn default() -> Self {
        let limits = Limits::default();
        Self {
            chunk_size: limits.max_chunk_size.min(DEFAULT_CHUNK_SIZE),
            limits,
            profile: Profile::Balanced,
            write_index: false,
        }
    }
}

impl Compressor {
    /// Creates a new engine after validating `limits`.
    pub fn new(limits: Limits) -> Result<Self> {
        Self::with_profile(limits, Profile::Balanced)
    }

    /// Creates a new engine with explicit `limits` and compression `profile`.
    pub fn with_profile(limits: Limits, profile: Profile) -> Result<Self> {
        let chunk_size = limits.max_chunk_size.min(DEFAULT_CHUNK_SIZE);
        Self::with_options(limits, profile, chunk_size, false)
    }

    /// Creates a new engine with explicit `limits`, `profile`, writer `chunk_size`, and `write_index`.
    pub fn with_options(
        limits: Limits,
        profile: Profile,
        chunk_size: u32,
        write_index: bool,
    ) -> Result<Self> {
        limits.validate()?;
        if chunk_size == 0 || chunk_size > limits.max_chunk_size {
            return Err(Error::LimitExceeded(
                "chunk_size must be in 1..=limits.max_chunk_size",
            ));
        }
        Ok(Self {
            limits,
            profile,
            chunk_size,
            write_index,
        })
    }

    /// Returns the configured limits.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Returns the configured compression profile.
    pub fn profile(&self) -> Profile {
        self.profile
    }

    /// Computes bounded `(workers, queue_capacity)` fitting inside `limits.memory_budget`.
    pub fn plan_pipeline(&self) -> Result<(usize, usize)> {
        let chunk = self.chunk_size as usize;
        let per_worker = chunk.saturating_mul(3).saturating_add(CODEC_STATE_ESTIMATE);
        let min_mem = per_worker.saturating_add(chunk);
        if self.limits.memory_budget < min_mem {
            return Err(Error::LimitExceeded(
                "memory_budget is too small for configured chunk_size",
            ));
        }

        let mut workers = self.limits.max_workers.max(1);
        while workers > 1 {
            let needed = workers
                .saturating_mul(per_worker)
                .saturating_add(workers.saturating_mul(chunk));
            if needed <= self.limits.memory_budget {
                break;
            }
            workers -= 1;
        }

        let remaining = self.limits.memory_budget - workers * per_worker;
        let queue_cap = (remaining / chunk).clamp(1, workers * 2);
        Ok((workers, queue_cap))
    }

    /// Compresses `reader` into `writer` using the configured limits.
    pub fn compress_reader<R: Read, W: Write>(
        &self,
        reader: R,
        writer: W,
        declared_original_size: Option<u64>,
    ) -> Result<StreamStats> {
        self.compress_reader_with_cancel(reader, writer, declared_original_size, None)
    }

    /// Compresses `reader` into `writer` with cooperative cancellation support.
    pub fn compress_reader_with_cancel<R: Read, W: Write>(
        &self,
        reader: R,
        writer: W,
        declared_original_size: Option<u64>,
        cancel: Option<&CancelToken>,
    ) -> Result<StreamStats> {
        self.compress_reader_with_progress(reader, writer, declared_original_size, cancel, None)
    }

    /// Compresses `reader` into `writer` with cancellation and atomic byte-progress reporting.
    pub fn compress_reader_with_progress<R: Read, W: Write>(
        &self,
        mut reader: R,
        writer: W,
        declared_original_size: Option<u64>,
        cancel: Option<&CancelToken>,
        progress_bytes: Option<&AtomicU64>,
    ) -> Result<StreamStats> {
        let (workers, queue_cap) = self.plan_pipeline()?;
        let mut out = StreamWriter::new(writer, self.chunk_size, declared_original_size, true)?;
        if self.write_index {
            out.enable_index();
        }

        if workers == 1 {
            let mut buf = vec![0u8; self.chunk_size as usize];
            let mut best_payload = Vec::new();
            loop {
                check_cancelled(cancel)?;
                let n = read_full_chunk(&mut reader, &mut buf)?;
                if n == 0 {
                    break;
                }
                let chunk = &buf[..n];
                let (best_transform, best_tparams, best_codec, best_params) =
                    select_best_pipeline(chunk, self.profile, &mut best_payload)?;
                out.write_chunk(
                    best_codec,
                    best_transform,
                    &best_params,
                    &best_tparams,
                    &best_payload,
                    chunk,
                )?;
                if let Some(p) = progress_bytes {
                    p.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                }
            }
            return out.finish();
        }

        type EncodedChunk = (
            u64,
            TransformId,
            Vec<u8>,
            CodecId,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
        );
        let (job_tx, job_rx) = mpsc::sync_channel::<(u64, Vec<u8>)>(queue_cap);
        let (res_tx, res_rx) = mpsc::sync_channel::<Result<EncodedChunk>>(queue_cap);
        let job_rx = Arc::new(Mutex::new(job_rx));
        let profile = self.profile;

        std::thread::scope(|s| -> Result<StreamStats> {
            for _ in 0..workers {
                let rx = Arc::clone(&job_rx);
                let tx = res_tx.clone();
                s.spawn(move || {
                    loop {
                        if cancel.is_some_and(CancelToken::is_cancelled) {
                            break;
                        }
                        let item = rx.lock().unwrap().recv();
                        let Ok((seq, chunk)) = item else {
                            break;
                        };
                        let mut payload = Vec::new();
                        let res = select_best_pipeline(&chunk, profile, &mut payload).map(
                            |(transform, tparams, codec, cparams)| {
                                (seq, transform, tparams, codec, cparams, payload, chunk)
                            },
                        );
                        if tx.send(res).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(res_tx);

            let mut next_seq = 0u64;
            let mut reorder: BTreeMap<u64, EncodedChunk> = BTreeMap::new();
            let mut job_tx = Some(job_tx);
            let mut seq = 0u64;
            let chunk_size = self.chunk_size as usize;

            loop {
                check_cancelled(cancel)?;
                let mut buf = vec![0u8; chunk_size];
                let n = read_full_chunk(&mut reader, &mut buf)?;
                if n == 0 {
                    break;
                }
                buf.truncate(n);
                if let Some(tx) = &job_tx {
                    if tx.send((seq, buf)).is_err() {
                        break;
                    }
                }
                seq += 1;

                while let Ok(msg) = res_rx.try_recv() {
                    let item = msg?;
                    reorder.insert(item.0, item);
                    while let Some((_, transform, tparams, codec, cparams, payload, raw)) =
                        reorder.remove(&next_seq)
                    {
                        out.write_chunk(codec, transform, &cparams, &tparams, &payload, &raw)?;
                        if let Some(p) = progress_bytes {
                            p.fetch_add(raw.len() as u64, Ordering::Relaxed);
                        }
                        next_seq += 1;
                    }
                }
            }
            drop(job_tx.take());

            for msg in res_rx {
                check_cancelled(cancel)?;
                let item = msg?;
                reorder.insert(item.0, item);
                while let Some((_, transform, tparams, codec, cparams, payload, raw)) =
                    reorder.remove(&next_seq)
                {
                    out.write_chunk(codec, transform, &cparams, &tparams, &payload, &raw)?;
                    if let Some(p) = progress_bytes {
                        p.fetch_add(raw.len() as u64, Ordering::Relaxed);
                    }
                    next_seq += 1;
                }
            }

            check_cancelled(cancel)?;
            out.finish()
        })
    }

    /// Decompresses `reader` into `writer`, validating every checksum and limit.
    pub fn decompress_reader<R: Read, W: Write>(
        &self,
        reader: R,
        writer: W,
    ) -> Result<StreamStats> {
        self.decompress_reader_with_cancel(reader, writer, None)
    }

    /// Decompresses `reader` into `writer` with cooperative cancellation support.
    pub fn decompress_reader_with_cancel<R: Read, W: Write>(
        &self,
        reader: R,
        writer: W,
        cancel: Option<&CancelToken>,
    ) -> Result<StreamStats> {
        self.decompress_reader_with_progress(reader, writer, cancel, None)
    }

    /// Decompresses `reader` into `writer` with cancellation and atomic byte-progress reporting.
    pub fn decompress_reader_with_progress<R: Read, W: Write>(
        &self,
        reader: R,
        mut writer: W,
        cancel: Option<&CancelToken>,
        progress_bytes: Option<&AtomicU64>,
    ) -> Result<StreamStats> {
        let (workers, queue_cap) = self.plan_pipeline()?;
        let mut stream = StreamReader::open(reader, &self.limits)?;

        if workers == 1 {
            let mut decoded = Vec::new();
            while let Some(chunk) = stream.next_chunk()? {
                check_cancelled(cancel)?;
                decode_chunk_record(&chunk, &mut decoded)?;
                stream.update_digest(&decoded);
                writer.write_all(&decoded)?;
                if let Some(p) = progress_bytes {
                    p.fetch_add(decoded.len() as u64, Ordering::Relaxed);
                }
            }
            writer.flush()?;
            return stream.finish();
        }

        let (job_tx, job_rx) = mpsc::sync_channel::<nxc_format::ChunkRecord>(queue_cap);
        let (res_tx, res_rx) = mpsc::sync_channel::<Result<(u64, Vec<u8>)>>(queue_cap);
        let job_rx = Arc::new(Mutex::new(job_rx));

        std::thread::scope(|s| -> Result<StreamStats> {
            for _ in 0..workers {
                let rx = Arc::clone(&job_rx);
                let tx = res_tx.clone();
                s.spawn(move || {
                    loop {
                        if cancel.is_some_and(CancelToken::is_cancelled) {
                            break;
                        }
                        let Ok(chunk) = rx.lock().unwrap().recv() else {
                            break;
                        };
                        let mut decoded = Vec::new();
                        let res = decode_chunk_record(&chunk, &mut decoded)
                            .map(|()| (chunk.sequence, decoded));
                        if tx.send(res).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(res_tx);

            let stream_ref = &mut stream;
            let mut next_seq = 0u64;
            let mut reorder: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
            let mut job_tx = Some(job_tx);

            while let Some(chunk) = stream_ref.next_chunk()? {
                check_cancelled(cancel)?;
                if let Some(tx) = &job_tx {
                    if tx.send(chunk).is_err() {
                        break;
                    }
                }
                while let Ok(msg) = res_rx.try_recv() {
                    let (seq, data) = msg?;
                    reorder.insert(seq, data);
                    while let Some(buf) = reorder.remove(&next_seq) {
                        stream_ref.update_digest(&buf);
                        writer.write_all(&buf)?;
                        if let Some(p) = progress_bytes {
                            p.fetch_add(buf.len() as u64, Ordering::Relaxed);
                        }
                        next_seq += 1;
                    }
                }
            }
            drop(job_tx.take());

            for msg in res_rx {
                check_cancelled(cancel)?;
                let (seq, data) = msg?;
                reorder.insert(seq, data);
                while let Some(buf) = reorder.remove(&next_seq) {
                    stream_ref.update_digest(&buf);
                    writer.write_all(&buf)?;
                    if let Some(p) = progress_bytes {
                        p.fetch_add(buf.len() as u64, Ordering::Relaxed);
                    }
                    next_seq += 1;
                }
            }

            writer.flush()?;
            stream.finish()
        })
    }

    /// Extracts a single chunk by index from a seekable NXC stream that has an INDEX record.
    pub fn extract_chunk<R: Read + Seek>(
        &self,
        mut reader: R,
        chunk_index: u64,
    ) -> Result<Vec<u8>> {
        let index = read_index(&mut reader, &self.limits)?;
        let idx = usize::try_from(chunk_index)
            .map_err(|_| Error::LimitExceeded("chunk index exceeds usize"))?;
        let entry = index
            .get(idx)
            .ok_or(Error::MalformedFormat("chunk index out of range"))?;
        let chunk = read_chunk_at(&mut reader, entry, chunk_index, &self.limits)?;
        let mut decoded = Vec::new();
        decode_chunk_record(&chunk, &mut decoded)?;
        Ok(decoded)
    }

    /// Inspects an NXC stream without decoding chunk payloads.
    pub fn inspect_reader<R: Read>(&self, reader: R) -> Result<StreamInfo> {
        StreamReader::open(reader, &self.limits)?.inspect()
    }

    /// Fully decodes and verifies an NXC stream, discarding the output bytes.
    pub fn test_reader<R: Read>(&self, reader: R) -> Result<StreamStats> {
        self.decompress_reader(reader, std::io::sink())
    }

    /// Compresses `src` into `dst` via a temporary file, renaming only on success.
    pub fn compress_file(&self, src: &Path, dst: &Path) -> Result<StreamStats> {
        let src_file = File::open(src)?;
        let original_size = src_file.metadata().ok().map(|m| m.len());
        let reader = BufReader::new(src_file);
        write_atomic(dst, |writer| {
            self.compress_reader(reader, writer, original_size)
        })
    }

    /// Decompresses `src` into `dst` via a temporary file, renaming only on success.
    pub fn decompress_file(&self, src: &Path, dst: &Path) -> Result<StreamStats> {
        let reader = BufReader::new(File::open(src)?);
        write_atomic(dst, |writer| self.decompress_reader(reader, writer))
    }

    /// Inspects an NXC file on disk.
    pub fn inspect_file(&self, path: &Path) -> Result<StreamInfo> {
        self.inspect_reader(BufReader::new(File::open(path)?))
    }

    /// Verifies an NXC file on disk by decoding and checking all hashes.
    pub fn test_file(&self, path: &Path) -> Result<StreamStats> {
        self.test_reader(BufReader::new(File::open(path)?))
    }

    /// Compresses a directory tree into a `.tar.nxc` archive using bounded streaming.
    pub fn compress_dir(
        &self,
        src_dir: &Path,
        dst_file: &Path,
        cancel: Option<&CancelToken>,
        progress_bytes: Option<&AtomicU64>,
    ) -> Result<StreamStats> {
        archive::compress_dir(self, src_dir, dst_file, cancel, progress_bytes)
    }

    /// Extracts a `.tar.nxc` archive into `dst_dir` with strict path sanitization.
    pub fn decompress_dir(
        &self,
        src_file: &Path,
        dst_dir: &Path,
        cancel: Option<&CancelToken>,
        progress_bytes: Option<&AtomicU64>,
    ) -> Result<StreamStats> {
        archive::decompress_dir(self, src_file, dst_dir, cancel, progress_bytes)
    }

    /// Returns `true` if `path` is a `.nxc` stream containing a `ustar` folder archive.
    pub fn is_tar_archive(&self, path: &Path) -> Result<bool> {
        archive::is_tar_archive(self, path)
    }

    /// Lists entries inside a `.nxc` folder archive without writing files to disk.
    pub fn list_dir_entries(&self, src_file: &Path) -> Result<Vec<ArchiveEntry>> {
        archive::list_dir_entries(self, src_file)
    }

    /// Extracts a single file entry from a `.nxc` folder archive to `dst_file`.
    pub fn extract_dir_entry(
        &self,
        src_file: &Path,
        entry_path: &str,
        dst_file: &Path,
    ) -> Result<()> {
        archive::extract_dir_entry(self, src_file, entry_path, dst_file)
    }
}

pub(crate) fn decode_chunk_record(
    chunk: &nxc_format::ChunkRecord,
    out: &mut Vec<u8>,
) -> Result<()> {
    if chunk.transform_id == TransformId::None {
        if !chunk.transform_params.is_empty() {
            return Err(Error::InvalidCodecStream(
                "None transform does not accept parameters",
            ));
        }
        decode_with_id(
            chunk.codec_id,
            &chunk.payload,
            &chunk.codec_params,
            chunk.uncompressed_len as usize,
            out,
        )?;
    } else {
        let mut transformed = Vec::new();
        decode_with_id(
            chunk.codec_id,
            &chunk.payload,
            &chunk.codec_params,
            chunk.uncompressed_len as usize,
            &mut transformed,
        )?;
        inverse_transform_with_id(
            chunk.transform_id,
            &transformed,
            &chunk.transform_params,
            out,
        )?;
    }
    if out.len() != chunk.uncompressed_len as usize {
        return Err(Error::InvalidCodecStream(
            "decoded length mismatch against chunk header",
        ));
    }
    Ok(())
}

fn check_cancelled(cancel: Option<&CancelToken>) -> Result<()> {
    if cancel.is_some_and(CancelToken::is_cancelled) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

fn read_full_chunk<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize> {
    let mut read = 0;
    while read < buf.len() {
        match reader.read(&mut buf[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(Error::Io(err)),
        }
    }
    Ok(read)
}

fn write_atomic<F, T>(dst: &Path, f: F) -> Result<T>
where
    F: FnOnce(BufWriter<File>) -> Result<T>,
{
    let tmp = temp_path_for(dst)?;
    let file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let res = f(BufWriter::new(file));
    match res {
        Ok(val) => {
            if let Err(err) = std::fs::rename(&tmp, dst) {
                let _ = std::fs::remove_file(&tmp);
                return Err(Error::Io(err));
            }
            Ok(val)
        }
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            Err(err)
        }
    }
}

fn temp_path_for(dst: &Path) -> Result<PathBuf> {
    let parent = dst.parent().unwrap_or_else(|| Path::new("."));
    let name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(Error::MalformedFormat("invalid destination file name"))?;
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok(parent.join(format!(".{name}.tmp.{pid}.{nanos}")))
}
