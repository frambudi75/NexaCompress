//! Streaming ustar archive packing/unpacking for folder compression with strict path sanitization.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;

use nxc_core::{CancelToken, Error, Result};
use nxc_format::StreamReader;

use crate::{Compressor, StreamStats, decode_chunk_record, write_atomic};

const BLOCK: usize = 512;

/// Entry metadata inside a `.nxc` folder archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// Sanitized relative path inside the archive.
    pub path: String,
    /// Uncompressed size in bytes (0 for directories).
    pub size: u64,
    /// Whether this entry is a directory.
    pub is_dir: bool,
}

/// Peeks at the first chunk of an NXC file to detect whether it holds a `ustar` folder archive.
pub fn is_tar_archive(engine: &Compressor, path: &Path) -> Result<bool> {
    let mut reader = StreamReader::open(BufReader::new(File::open(path)?), engine.limits())?;
    let Some(chunk) = reader.next_chunk()? else {
        return Ok(false);
    };
    let mut decoded = Vec::new();
    decode_chunk_record(&chunk, &mut decoded)?;
    Ok(decoded.len() >= 263 && &decoded[257..263] == b"ustar\0")
}

/// Compresses a directory tree into a `.tar.nxc` stream using bounded streaming memory.
pub fn compress_dir(
    engine: &Compressor,
    src_dir: &Path,
    dst_file: &Path,
    cancel: Option<&CancelToken>,
    progress_bytes: Option<&AtomicU64>,
) -> Result<StreamStats> {
    if !src_dir.is_dir() {
        return Err(Error::MalformedFormat("source path is not a directory"));
    }

    let (tx, rx) = mpsc::sync_channel::<Result<Vec<u8>>>(8);
    let src_owned = src_dir.to_path_buf();
    let cancel_owned = cancel.cloned();

    thread::scope(|s| -> Result<StreamStats> {
        let producer = s.spawn(move || {
            let mut writer = ChannelWriter::new(tx);
            let res = write_tar_dir(&src_owned, &mut writer, cancel_owned.as_ref());
            if let Err(err) = res {
                let _ = writer.tx.send(Err(err));
            } else {
                let _ = writer.flush();
            }
        });

        let reader = ChannelReader::new(rx);
        let stats = write_atomic(dst_file, |out| {
            engine.compress_reader_with_progress(reader, out, None, cancel, progress_bytes)
        })?;
        let _ = producer.join();
        Ok(stats)
    })
}

/// Lists all sanitized entries inside a `.nxc` `ustar` folder archive without writing to disk.
pub fn list_dir_entries(engine: &Compressor, src_file: &Path) -> Result<Vec<ArchiveEntry>> {
    with_tar_stream(engine, src_file, |reader| {
        let mut entries = Vec::new();
        let mut hdr = [0u8; BLOCK];
        let dummy_root = Path::new(".");
        while let Some((full_name, size, typeflag)) = read_tar_entry_header(reader, &mut hdr)? {
            let _ = sanitize_rel_path(dummy_root, &full_name)?;
            match typeflag {
                b'5' => entries.push(ArchiveEntry {
                    path: full_name,
                    size: 0,
                    is_dir: true,
                }),
                b'0' | 0 => {
                    entries.push(ArchiveEntry {
                        path: full_name,
                        size,
                        is_dir: false,
                    });
                    copy_tar_payload(reader, size, None)?;
                }
                _ => {
                    return Err(Error::UnsupportedFeature(
                        "archive contains unsupported entry type (symlinks/devices disallowed)",
                    ));
                }
            }
        }
        Ok(entries)
    })
}

/// Extracts a single file entry from a `.nxc` `ustar` folder archive into `dst_file`.
pub fn extract_dir_entry(
    engine: &Compressor,
    src_file: &Path,
    entry_path: &str,
    dst_file: &Path,
) -> Result<()> {
    let target_name = entry_path.to_owned();
    let dst_owned = dst_file.to_path_buf();
    let max_out = engine.limits().max_total_output;
    with_tar_stream(engine, src_file, move |reader| {
        let mut hdr = [0u8; BLOCK];
        let dummy_root = Path::new(".");
        loop {
            let Some((full_name, size, typeflag)) = read_tar_entry_header(reader, &mut hdr)? else {
                return Err(Error::MalformedFormat("archive entry not found"));
            };
            let _ = sanitize_rel_path(dummy_root, &full_name)?;
            match typeflag {
                b'5' => {}
                b'0' | 0 => {
                    if full_name == target_name {
                        if let Some(max) = max_out {
                            if size > max {
                                return Err(Error::LimitExceeded(
                                    "extracted archive exceeds limit",
                                ));
                            }
                        }
                        if let Some(parent) = dst_owned.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        let mut out = BufWriter::new(File::create(&dst_owned)?);
                        copy_tar_payload(reader, size, Some(&mut out))?;
                        out.flush()?;
                        return Ok(());
                    }
                    copy_tar_payload(reader, size, None)?;
                }
                _ => {
                    return Err(Error::UnsupportedFeature(
                        "archive contains unsupported entry type (symlinks/devices disallowed)",
                    ));
                }
            }
        }
    })
}

fn with_tar_stream<T, F>(engine: &Compressor, src_file: &Path, f: F) -> Result<T>
where
    T: Send,
    F: FnOnce(&mut ChannelReader) -> Result<T> + Send,
{
    let (tx, rx) = mpsc::sync_channel::<Result<Vec<u8>>>(8);
    thread::scope(|s| -> Result<T> {
        let consumer = s.spawn(move || -> Result<T> {
            let mut reader = ChannelReader::new(rx);
            f(&mut reader)
        });
        let file = BufReader::new(File::open(src_file)?);
        let writer = ChannelWriter::new(tx);
        let decomp_res = engine.decompress_reader_with_progress(file, writer, None, None);
        let out = consumer.join().map_err(|_| Error::Cancelled)??;
        // Early consumer exit (e.g., single-entry extract) drops rx and causes BrokenPipe in writer.
        if let Err(err) = decomp_res {
            if !matches!(&err, Error::Io(io_err) if io_err.kind() == io::ErrorKind::BrokenPipe) {
                return Err(err);
            }
        }
        Ok(out)
    })
}
/// Decompresses a `.tar.nxc` archive into `dst_dir`, rejecting unsafe paths and symlinks.
pub fn decompress_dir(
    engine: &Compressor,
    src_file: &Path,
    dst_dir: &Path,
    cancel: Option<&CancelToken>,
    progress_bytes: Option<&AtomicU64>,
) -> Result<StreamStats> {
    fs::create_dir_all(dst_dir)?;
    let (tx, rx) = mpsc::sync_channel::<Result<Vec<u8>>>(8);
    let dst_owned = dst_dir.to_path_buf();
    let max_out = engine.limits().max_total_output;

    thread::scope(|s| -> Result<StreamStats> {
        let consumer = s.spawn(move || -> Result<()> {
            let mut reader = ChannelReader::new(rx);
            extract_tar_stream(&mut reader, &dst_owned, max_out)
        });

        let file = BufReader::new(File::open(src_file)?);
        let writer = ChannelWriter::new(tx);
        let stats = engine.decompress_reader_with_progress(file, writer, cancel, progress_bytes)?;
        consumer.join().map_err(|_| Error::Cancelled)??;
        Ok(stats)
    })
}

struct ChannelWriter {
    tx: SyncSender<Result<Vec<u8>>>,
    buf: Vec<u8>,
}

impl ChannelWriter {
    fn new(tx: SyncSender<Result<Vec<u8>>>) -> Self {
        Self {
            tx,
            buf: Vec::with_capacity(64 * 1024),
        }
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= 64 * 1024 {
            let chunk = std::mem::replace(&mut self.buf, Vec::with_capacity(64 * 1024));
            if self.tx.send(Ok(chunk)).is_err() {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "receiver closed"));
            }
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            let chunk = std::mem::take(&mut self.buf);
            if self.tx.send(Ok(chunk)).is_err() {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "receiver closed"));
            }
        }
        Ok(())
    }
}

struct ChannelReader {
    rx: Receiver<Result<Vec<u8>>>,
    cur: Vec<u8>,
    pos: usize,
    eof: bool,
}

impl ChannelReader {
    fn new(rx: Receiver<Result<Vec<u8>>>) -> Self {
        Self {
            rx,
            cur: Vec::new(),
            pos: 0,
            eof: false,
        }
    }
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.eof {
            return Ok(0);
        }
        while self.pos >= self.cur.len() {
            match self.rx.recv() {
                Ok(Ok(buf)) => {
                    self.cur = buf;
                    self.pos = 0;
                }
                Ok(Err(err)) => return Err(io::Error::other(err.to_string())),
                Err(_) => {
                    self.eof = true;
                    return Ok(0);
                }
            }
        }
        let n = (self.cur.len() - self.pos).min(out.len());
        out[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

fn write_tar_dir(root: &Path, out: &mut ChannelWriter, cancel: Option<&CancelToken>) -> Result<()> {
    write_dir_recursive(root, root, out, cancel)?;
    let zeros = [0u8; BLOCK * 2];
    out.write_all(&zeros)?;
    out.flush()?;
    Ok(())
}

fn write_dir_recursive(
    root: &Path,
    dir: &Path,
    out: &mut ChannelWriter,
    cancel: Option<&CancelToken>,
) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<std::result::Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(Error::Cancelled);
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            // Skip symlinks to prevent symlink-escape archives.
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|_| Error::MalformedFormat("invalid relative path"))?;
        let rel_str = path_to_unix(rel)?;

        if meta.is_dir() {
            let dir_name = format!("{rel_str}/");
            write_ustar_header(&dir_name, 0, b'5', out)?;
            write_dir_recursive(root, &path, out, cancel)?;
        } else if meta.is_file() {
            let len = meta.len();
            write_ustar_header(&rel_str, len, b'0', out)?;
            let mut file = BufReader::new(File::open(&path)?);
            let mut buf = [0u8; 64 * 1024];
            let mut written = 0u64;
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
                written += n as u64;
            }
            if written != len {
                return Err(Error::MalformedFormat("file changed size while archiving"));
            }
            let rem = (len % BLOCK as u64) as usize;
            if rem != 0 {
                let pad = [0u8; BLOCK];
                out.write_all(&pad[..BLOCK - rem])?;
            }
        }
    }
    Ok(())
}

fn path_to_unix(rel: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => {
                let st = s
                    .to_str()
                    .ok_or(Error::MalformedFormat("non-UTF8 path in archive"))?;
                parts.push(st);
            }
            _ => return Err(Error::MalformedFormat("unsafe path component")),
        }
    }
    Ok(parts.join("/"))
}

fn write_ustar_header(name: &str, size: u64, typeflag: u8, out: &mut dyn Write) -> Result<()> {
    let (prefix, short_name) = split_ustar_name(name)?;
    let mut hdr = [0u8; BLOCK];
    hdr[..short_name.len()].copy_from_slice(short_name.as_bytes());
    let mode = if typeflag == b'5' {
        b"0000755\0"
    } else {
        b"0000644\0"
    };
    hdr[100..108].copy_from_slice(mode);
    hdr[108..116].copy_from_slice(b"0000000\0");
    hdr[116..124].copy_from_slice(b"0000000\0");
    let size_oct = format!("{size:011o}\0");
    if size_oct.len() != 12 {
        return Err(Error::LimitExceeded("file exceeds ustar 8 GiB limit"));
    }
    hdr[124..136].copy_from_slice(size_oct.as_bytes());
    hdr[136..148].copy_from_slice(b"00000000000\0");
    hdr[148..156].copy_from_slice(b"        ");
    hdr[156] = typeflag;
    hdr[257..263].copy_from_slice(b"ustar\0");
    hdr[263..265].copy_from_slice(b"00");
    if !prefix.is_empty() {
        hdr[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    }
    let csum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
    let csum_str = format!("{csum:06o}\0 ");
    hdr[148..156].copy_from_slice(csum_str.as_bytes());
    out.write_all(&hdr)?;
    Ok(())
}

fn split_ustar_name(name: &str) -> Result<(&str, &str)> {
    if name.len() <= 100 {
        return Ok(("", name));
    }
    if name.len() > 255 {
        return Err(Error::LimitExceeded("archive path exceeds 255 bytes"));
    }
    for (idx, _) in name.match_indices('/') {
        let prefix = &name[..idx];
        let rest = &name[idx + 1..];
        if prefix.len() <= 155 && rest.len() <= 100 {
            return Ok((prefix, rest));
        }
    }
    Err(Error::LimitExceeded("archive path cannot fit ustar header"))
}

fn extract_tar_stream<R: Read>(
    reader: &mut R,
    dst_dir: &Path,
    max_total_output: Option<u64>,
) -> Result<()> {
    let mut hdr = [0u8; BLOCK];
    let mut total_extracted = 0u64;

    while let Some((full_name, size, typeflag)) = read_tar_entry_header(reader, &mut hdr)? {
        let target = sanitize_rel_path(dst_dir, &full_name)?;

        match typeflag {
            b'5' => {
                fs::create_dir_all(&target)?;
            }
            b'0' | 0 => {
                total_extracted = total_extracted
                    .checked_add(size)
                    .ok_or(Error::LimitExceeded("extracted archive size overflow"))?;
                if let Some(max_out) = max_total_output {
                    if total_extracted > max_out {
                        return Err(Error::LimitExceeded("extracted archive exceeds limit"));
                    }
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut out = BufWriter::new(File::create(&target)?);
                copy_tar_payload(reader, size, Some(&mut out))?;
                out.flush()?;
            }
            _ => {
                return Err(Error::UnsupportedFeature(
                    "archive contains unsupported entry type (symlinks/devices disallowed)",
                ));
            }
        }
    }
    Ok(())
}

fn read_tar_entry_header<R: Read>(
    reader: &mut R,
    hdr: &mut [u8; BLOCK],
) -> Result<Option<(String, u64, u8)>> {
    if !read_exact_or_eof(reader, hdr)? {
        return Err(Error::Truncated);
    }
    if hdr.iter().all(|&b| b == 0) {
        return Ok(None);
    }
    verify_tar_checksum(hdr)?;

    let name = parse_cstr(&hdr[0..100])?;
    let prefix = parse_cstr(&hdr[345..500])?;
    let full_name = if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    };
    let size = parse_octal(&hdr[124..136])?;
    let typeflag = hdr[156];
    Ok(Some((full_name, size, typeflag)))
}

fn copy_tar_payload<R: Read>(
    reader: &mut R,
    size: u64,
    mut out: Option<&mut dyn Write>,
) -> Result<()> {
    let mut remaining = size;
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let to_read = remaining.min(buf.len() as u64) as usize;
        reader.read_exact(&mut buf[..to_read]).map_err(|e| {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                Error::Truncated
            } else {
                Error::Io(e)
            }
        })?;
        if let Some(ref mut w) = out {
            w.write_all(&buf[..to_read])?;
        }
        remaining -= to_read as u64;
    }
    let rem = (size % BLOCK as u64) as usize;
    if rem != 0 {
        let mut pad = [0u8; BLOCK];
        reader.read_exact(&mut pad[..BLOCK - rem]).map_err(|e| {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                Error::Truncated
            } else {
                Error::Io(e)
            }
        })?;
    }
    Ok(())
}

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<bool> {
    let mut read = 0;
    while read < buf.len() {
        match reader.read(&mut buf[read..]) {
            Ok(0) if read == 0 => return Ok(false),
            Ok(0) => return Err(Error::Truncated),
            Ok(n) => read += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::Io(e)),
        }
    }
    Ok(true)
}

fn verify_tar_checksum(hdr: &[u8; BLOCK]) -> Result<()> {
    let expected = parse_octal(&hdr[148..156])?;
    let mut sum = 0u64;
    for (i, &b) in hdr.iter().enumerate() {
        if (148..156).contains(&i) {
            sum += u64::from(b' ');
        } else {
            sum += u64::from(b);
        }
    }
    if sum != expected {
        return Err(Error::ChecksumMismatch("tar entry header"));
    }
    Ok(())
}

fn parse_cstr(slice: &[u8]) -> Result<&str> {
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    std::str::from_utf8(&slice[..end])
        .map_err(|_| Error::MalformedFormat("non-UTF8 tar header string"))
}

fn parse_octal(slice: &[u8]) -> Result<u64> {
    let s = parse_cstr(slice)?.trim();
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(s, 8).map_err(|_| Error::MalformedFormat("invalid tar octal field"))
}

fn sanitize_rel_path(dst_dir: &Path, raw: &str) -> Result<PathBuf> {
    if raw.is_empty() || raw.contains('\\') || raw.contains(':') || raw.starts_with('/') {
        return Err(Error::MalformedFormat("unsafe archive path"));
    }
    let mut out = dst_dir.to_path_buf();
    let mut any = false;
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(Error::MalformedFormat("path traversal in archive"));
        }
        out.push(seg);
        any = true;
    }
    if !any {
        return Err(Error::MalformedFormat("empty archive entry path"));
    }
    Ok(out)
}
