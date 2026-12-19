//! NXC container format reader and writer.

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};

pub use nxc_core::{
    CodecId, Error, Limits, MAX_CHUNK_CEILING, MAX_METADATA_CEILING, MAX_PARAMS_CEILING, Result,
    TransformId,
};

/// Stream header magic bytes (`\x89NXC`).
pub const MAGIC: [u8; 4] = [0x89, b'N', b'X', b'C'];

/// Trailer magic bytes (`MAGIC` reversed).
pub const END_MAGIC: [u8; 4] = [b'C', b'X', b'N', 0x89];

/// Current stable format major version.
pub const FORMAT_MAJOR: u16 = 1;

/// Current stable format minor version.
pub const FORMAT_MINOR: u16 = 0;

/// Header flag: END record carries a BLAKE3-256 digest of the uncompressed content.
pub const FLAG_CONTENT_DIGEST: u32 = 1 << 0;

const MANDATORY_HEADER_FLAGS: u32 = 0x0000_FFFF;

const RECORD_CHUNK: u8 = 0x01;
const RECORD_INDEX: u8 = 0x02;
const RECORD_END: u8 = 0x03;

const END_FLAG_DIGEST_PRESENT: u8 = 1 << 0;
const END_FLAG_INDEX_PRESENT: u8 = 1 << 1;

const MAX_METADATA_VALUE_LEN: usize = 4096;
const TAG_ORIGINAL_NAME: u16 = 0x0001;
const TAG_MEDIA_HINT: u16 = 0x0002;
const TAG_CREATOR: u16 = 0x0003;
const TAG_PROFILE: u16 = 0x0004;
const TAG_MANDATORY_BIT: u16 = 0x8000;

/// Parsed NXC stream header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamHeader {
    /// Incompatible format generation.
    pub format_major: u16,
    /// Compatible feature revision.
    pub format_minor: u16,
    /// Header flags bitmask.
    pub header_flags: u32,
    /// Declared total uncompressed size, if known.
    pub declared_original_size: Option<u64>,
    /// Maximum uncompressed chunk size in this stream.
    pub max_chunk_size: u32,
    /// Byte length of the metadata block following the header.
    pub metadata_length: u32,
}

/// Summary statistics for a completed NXC stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamStats {
    /// Number of CHUNK records in the stream.
    pub chunk_count: u64,
    /// Total uncompressed bytes across all chunks.
    pub total_uncompressed: u64,
    /// Total compressed bytes written or read (container framing included).
    pub total_stream_bytes: u64,
}

/// Decoded metadata entry from the stream metadata block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataEntry {
    /// Metadata tag identifier.
    pub tag: u16,
    /// Raw tag value bytes.
    pub value: Vec<u8>,
}

/// A validated CHUNK record read from an NXC stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkRecord {
    /// Chunk sequence number (0-indexed).
    pub sequence: u64,
    /// Codec identifier for this chunk.
    pub codec_id: CodecId,
    /// Transform identifier for this chunk.
    pub transform_id: TransformId,
    /// Expected uncompressed byte length after decoding and inverse transform.
    pub uncompressed_len: u32,
    /// Codec parameters.
    pub codec_params: Vec<u8>,
    /// Transform parameters.
    pub transform_params: Vec<u8>,
    /// Encoded chunk payload.
    pub payload: Vec<u8>,
}

/// High-level stream information returned by inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    /// Parsed stream header.
    pub header: StreamHeader,
    /// Parsed metadata entries.
    pub metadata: Vec<MetadataEntry>,
    /// Number of CHUNK records.
    pub chunk_count: u64,
    /// Total uncompressed bytes across all chunks.
    pub total_uncompressed: u64,
    /// Total compressed payload bytes across all chunks.
    pub total_payload_bytes: u64,
    /// Whether an INDEX record was present.
    pub has_index: bool,
    /// Whether a BLAKE3 content digest was present.
    pub has_digest: bool,
}

/// Seekable chunk index entry mapping a chunk sequence number to its file offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexEntry {
    /// Byte offset of the CHUNK record from the start of the stream.
    pub record_offset: u64,
    /// Total byte length of the CHUNK record including header and CRC32C.
    pub record_len: u32,
    /// Uncompressed byte length of the chunk.
    pub uncompressed_len: u32,
}

/// Sequential NXC container writer.
pub struct StreamWriter<W: Write> {
    writer: W,
    max_chunk_size: u32,
    declared_original_size: Option<u64>,
    digest: Option<blake3::Hasher>,
    sequence: u64,
    total_uncompressed: u64,
    total_stream_bytes: u64,
    write_index: bool,
    index_entries: Vec<IndexEntry>,
}

impl<W: Write> StreamWriter<W> {
    /// Creates a new NXC stream writer and writes the 32-byte stream header.
    pub fn new(
        mut writer: W,
        max_chunk_size: u32,
        declared_original_size: Option<u64>,
        with_digest: bool,
    ) -> Result<Self> {
        if max_chunk_size == 0 || max_chunk_size > MAX_CHUNK_CEILING {
            return Err(Error::LimitExceeded("max_chunk_size out of range"));
        }

        let flags = if with_digest { FLAG_CONTENT_DIGEST } else { 0 };
        let declared = declared_original_size.unwrap_or(u64::MAX);

        let mut hdr = [0u8; 32];
        hdr[0..4].copy_from_slice(&MAGIC);
        hdr[4..6].copy_from_slice(&FORMAT_MAJOR.to_le_bytes());
        hdr[6..8].copy_from_slice(&FORMAT_MINOR.to_le_bytes());
        hdr[8..12].copy_from_slice(&flags.to_le_bytes());
        hdr[12..20].copy_from_slice(&declared.to_le_bytes());
        hdr[20..24].copy_from_slice(&max_chunk_size.to_le_bytes());
        hdr[24..28].copy_from_slice(&0u32.to_le_bytes());
        let crc = crc32c::crc32c(&hdr[0..28]);
        hdr[28..32].copy_from_slice(&crc.to_le_bytes());

        writer.write_all(&hdr)?;

        Ok(Self {
            writer,
            max_chunk_size,
            declared_original_size,
            digest: with_digest.then(blake3::Hasher::new),
            sequence: 0,
            total_uncompressed: 0,
            total_stream_bytes: 32,
            write_index: false,
            index_entries: Vec::new(),
        })
    }

    /// Enables writing an optional INDEX record before END for seekable partial extraction.
    pub fn enable_index(&mut self) {
        self.write_index = true;
    }

    /// Writes a single CHUNK record and updates stream totals and content digest.
    pub fn write_chunk(
        &mut self,
        codec_id: CodecId,
        transform_id: TransformId,
        codec_params: &[u8],
        transform_params: &[u8],
        payload: &[u8],
        uncompressed: &[u8],
    ) -> Result<()> {
        let uncompressed_len = u32::try_from(uncompressed.len())
            .map_err(|_| Error::LimitExceeded("chunk exceeds u32 length"))?;
        if uncompressed_len == 0 || uncompressed_len > self.max_chunk_size {
            return Err(Error::LimitExceeded(
                "uncompressed chunk length out of range",
            ));
        }

        let payload_len = u32::try_from(payload.len())
            .map_err(|_| Error::LimitExceeded("payload exceeds u32 length"))?;
        if codec_id == CodecId::Raw {
            if payload_len != uncompressed_len {
                return Err(Error::MalformedFormat(
                    "RAW payload length must equal uncompressed length",
                ));
            }
        } else if payload_len == 0 || payload_len >= uncompressed_len {
            return Err(Error::MalformedFormat(
                "non-RAW payload must be strictly smaller than uncompressed length",
            ));
        }

        let cp_len = u16::try_from(codec_params.len())
            .ok()
            .filter(|&n| n <= MAX_PARAMS_CEILING)
            .ok_or(Error::LimitExceeded("codec_params_len exceeds ceiling"))?;
        let tp_len = u16::try_from(transform_params.len())
            .ok()
            .filter(|&n| n <= MAX_PARAMS_CEILING)
            .ok_or(Error::LimitExceeded("transform_params_len exceeds ceiling"))?;

        let mut hdr = [0u8; 24];
        hdr[0] = RECORD_CHUNK;
        hdr[1] = codec_id as u8;
        hdr[2] = transform_id as u8;
        hdr[3] = 0; // chunk_flags
        hdr[4..12].copy_from_slice(&self.sequence.to_le_bytes());
        hdr[12..16].copy_from_slice(&uncompressed_len.to_le_bytes());
        hdr[16..20].copy_from_slice(&payload_len.to_le_bytes());
        hdr[20..22].copy_from_slice(&cp_len.to_le_bytes());
        hdr[22..24].copy_from_slice(&tp_len.to_le_bytes());

        let mut crc = crc32c::crc32c(&hdr);
        crc = crc32c::crc32c_append(crc, codec_params);
        crc = crc32c::crc32c_append(crc, transform_params);
        crc = crc32c::crc32c_append(crc, payload);

        self.writer.write_all(&hdr)?;
        self.writer.write_all(codec_params)?;
        self.writer.write_all(transform_params)?;
        self.writer.write_all(payload)?;
        self.writer.write_all(&crc.to_le_bytes())?;

        if let Some(hasher) = &mut self.digest {
            hasher.update(uncompressed);
        }

        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or(Error::LimitExceeded("chunk count overflow"))?;
        self.total_uncompressed = self
            .total_uncompressed
            .checked_add(u64::from(uncompressed_len))
            .ok_or(Error::LimitExceeded("total uncompressed overflow"))?;

        let record_bytes =
            24u64 + u64::from(cp_len) + u64::from(tp_len) + u64::from(payload_len) + 4;
        if self.write_index {
            let record_len = u32::try_from(record_bytes)
                .map_err(|_| Error::LimitExceeded("CHUNK record exceeds u32 length"))?;
            self.index_entries.push(IndexEntry {
                record_offset: self.total_stream_bytes,
                record_len,
                uncompressed_len,
            });
        }
        self.total_stream_bytes = self
            .total_stream_bytes
            .checked_add(record_bytes)
            .ok_or(Error::LimitExceeded("total stream bytes overflow"))?;

        Ok(())
    }

    /// Writes the optional INDEX, mandatory END record, and trailer, flushing the writer.
    pub fn finish(mut self) -> Result<StreamStats> {
        if let Some(declared) = self.declared_original_size {
            if declared != self.total_uncompressed {
                return Err(Error::MalformedFormat(
                    "declared_original_size does not match written bytes",
                ));
            }
        }

        let mut index_offset = 0u64;
        if self.write_index {
            index_offset = self.total_stream_bytes;
            let entry_count = self.index_entries.len() as u64;
            let mut idx_body = Vec::with_capacity(12 + self.index_entries.len() * 16 + 4);
            idx_body.push(RECORD_INDEX);
            idx_body.extend_from_slice(&[0u8; 3]);
            idx_body.extend_from_slice(&entry_count.to_le_bytes());
            for e in &self.index_entries {
                idx_body.extend_from_slice(&e.record_offset.to_le_bytes());
                idx_body.extend_from_slice(&e.record_len.to_le_bytes());
                idx_body.extend_from_slice(&e.uncompressed_len.to_le_bytes());
            }
            let idx_crc = crc32c::crc32c(&idx_body);
            idx_body.extend_from_slice(&idx_crc.to_le_bytes());
            self.writer.write_all(&idx_body)?;
            self.total_stream_bytes = self
                .total_stream_bytes
                .checked_add(idx_body.len() as u64)
                .ok_or(Error::LimitExceeded("total stream bytes overflow"))?;
        }

        let mut end_flags = if self.digest.is_some() {
            END_FLAG_DIGEST_PRESENT
        } else {
            0
        };
        if self.write_index {
            end_flags |= END_FLAG_INDEX_PRESENT;
        }

        let mut end_body = Vec::with_capacity(64);
        end_body.push(RECORD_END);
        end_body.push(end_flags);
        end_body.extend_from_slice(&0u16.to_le_bytes());
        end_body.extend_from_slice(&self.sequence.to_le_bytes());
        end_body.extend_from_slice(&self.total_uncompressed.to_le_bytes());
        end_body.extend_from_slice(&index_offset.to_le_bytes());
        if let Some(hasher) = self.digest {
            end_body.extend_from_slice(hasher.finalize().as_bytes());
        }
        let crc = crc32c::crc32c(&end_body);
        end_body.extend_from_slice(&crc.to_le_bytes());

        let end_len = u32::try_from(end_body.len())
            .map_err(|_| Error::LimitExceeded("END record length overflow"))?;
        self.writer.write_all(&end_body)?;
        self.writer.write_all(&end_len.to_le_bytes())?;
        self.writer.write_all(&END_MAGIC)?;
        self.writer.flush()?;

        self.total_stream_bytes = self
            .total_stream_bytes
            .checked_add(u64::from(end_len) + 8)
            .ok_or(Error::LimitExceeded("total stream bytes overflow"))?;

        Ok(StreamStats {
            chunk_count: self.sequence,
            total_uncompressed: self.total_uncompressed,
            total_stream_bytes: self.total_stream_bytes,
        })
    }
}

/// Sequential NXC container reader with strict upfront bounds validation.
pub struct StreamReader<R: Read> {
    reader: R,
    header: StreamHeader,
    metadata: Vec<MetadataEntry>,
    limits: Limits,
    sequence: u64,
    total_uncompressed: u64,
    total_payload_bytes: u64,
    total_stream_bytes: u64,
    index_seen: bool,
    end_seen: bool,
    end_digest: Option<[u8; 32]>,
    hasher: Option<blake3::Hasher>,
}

impl<R: Read> StreamReader<R> {
    /// Opens an NXC stream, validating the header and optional metadata block.
    pub fn open(mut reader: R, limits: &Limits) -> Result<Self> {
        limits.validate()?;

        let mut hdr = [0u8; 32];
        read_exact_or_truncated(&mut reader, &mut hdr)?;

        if hdr[0..4] != MAGIC {
            return Err(Error::InvalidMagic);
        }
        let expected_crc = u32::from_le_bytes(hdr[28..32].try_into().unwrap());
        if crc32c::crc32c(&hdr[0..28]) != expected_crc {
            return Err(Error::ChecksumMismatch("stream header"));
        }

        let format_major = u16::from_le_bytes(hdr[4..6].try_into().unwrap());
        let format_minor = u16::from_le_bytes(hdr[6..8].try_into().unwrap());
        if format_major != FORMAT_MAJOR {
            return Err(Error::UnsupportedVersion {
                major: format_major,
                minor: format_minor,
            });
        }

        let header_flags = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        if (header_flags & MANDATORY_HEADER_FLAGS) & !FLAG_CONTENT_DIGEST != 0 {
            return Err(Error::UnsupportedFeature("unknown mandatory header flag"));
        }

        let raw_original = u64::from_le_bytes(hdr[12..20].try_into().unwrap());
        let declared_original_size = (raw_original != u64::MAX).then_some(raw_original);

        let max_chunk_size = u32::from_le_bytes(hdr[20..24].try_into().unwrap());
        if max_chunk_size == 0 || max_chunk_size > limits.max_chunk_size {
            return Err(Error::LimitExceeded("stream max_chunk_size exceeds limit"));
        }

        let metadata_length = u32::from_le_bytes(hdr[24..28].try_into().unwrap());
        if metadata_length > limits.max_metadata_size {
            return Err(Error::LimitExceeded("metadata_length exceeds limit"));
        }

        let metadata = if metadata_length > 0 {
            read_metadata(&mut reader, metadata_length as usize)?
        } else {
            Vec::new()
        };

        let header = StreamHeader {
            format_major,
            format_minor,
            header_flags,
            declared_original_size,
            max_chunk_size,
            metadata_length,
        };
        let has_digest = (header_flags & FLAG_CONTENT_DIGEST) != 0;

        Ok(Self {
            reader,
            header,
            metadata,
            limits: *limits,
            sequence: 0,
            total_uncompressed: 0,
            total_payload_bytes: 0,
            total_stream_bytes: 32 + u64::from(metadata_length),
            index_seen: false,
            end_seen: false,
            end_digest: None,
            hasher: has_digest.then(blake3::Hasher::new),
        })
    }

    /// Returns the parsed stream header.
    pub fn header(&self) -> &StreamHeader {
        &self.header
    }

    /// Returns parsed metadata entries.
    pub fn metadata(&self) -> &[MetadataEntry] {
        &self.metadata
    }

    /// Feeds decoded uncompressed chunk bytes into the content digest verifier.
    pub fn update_digest(&mut self, uncompressed: &[u8]) {
        if let Some(hasher) = &mut self.hasher {
            hasher.update(uncompressed);
        }
    }

    /// Reads and validates the next CHUNK record, or returns `None` after validating END and EOF.
    pub fn next_chunk(&mut self) -> Result<Option<ChunkRecord>> {
        if self.end_seen {
            return Ok(None);
        }

        loop {
            let mut rtype = [0u8; 1];
            read_exact_or_truncated(&mut self.reader, &mut rtype)?;

            match rtype[0] {
                RECORD_CHUNK => {
                    if self.index_seen {
                        return Err(Error::MalformedFormat("CHUNK record after INDEX"));
                    }
                    return self.read_chunk_record().map(Some);
                }
                RECORD_INDEX => {
                    if self.index_seen {
                        return Err(Error::MalformedFormat("duplicate INDEX record"));
                    }
                    self.read_index_record()?;
                    self.index_seen = true;
                }
                RECORD_END => {
                    self.read_end_and_trailer()?;
                    self.end_seen = true;
                    return Ok(None);
                }
                _ => return Err(Error::UnsupportedFeature("unknown record type")),
            }
        }
    }

    /// Verifies the content digest (if enabled) and returns final stream statistics.
    pub fn finish(self) -> Result<StreamStats> {
        if !self.end_seen {
            return Err(Error::Truncated);
        }
        if let (Some(hasher), Some(expected)) = (&self.hasher, self.end_digest) {
            if hasher.finalize().as_bytes() != &expected {
                return Err(Error::ChecksumMismatch("content BLAKE3 digest"));
            }
        }
        Ok(StreamStats {
            chunk_count: self.sequence,
            total_uncompressed: self.total_uncompressed,
            total_stream_bytes: self.total_stream_bytes,
        })
    }

    /// Reads through the stream without decoding payloads and returns [`StreamInfo`].
    pub fn inspect(mut self) -> Result<StreamInfo> {
        while self.next_chunk()?.is_some() {}
        Ok(StreamInfo {
            header: self.header,
            metadata: self.metadata,
            chunk_count: self.sequence,
            total_uncompressed: self.total_uncompressed,
            total_payload_bytes: self.total_payload_bytes,
            has_index: self.index_seen,
            has_digest: self.end_digest.is_some(),
        })
    }

    fn read_chunk_record(&mut self) -> Result<ChunkRecord> {
        let mut hdr = [0u8; 24];
        hdr[0] = RECORD_CHUNK;
        read_exact_or_truncated(&mut self.reader, &mut hdr[1..])?;

        let codec_id = CodecId::try_from(hdr[1])?;
        let transform_id = TransformId::try_from(hdr[2])?;
        if hdr[3] != 0 {
            return Err(Error::UnsupportedFeature("non-zero chunk_flags"));
        }

        let sequence = u64::from_le_bytes(hdr[4..12].try_into().unwrap());
        if sequence != self.sequence {
            return Err(Error::MalformedFormat("unexpected chunk sequence number"));
        }

        let uncompressed_len = u32::from_le_bytes(hdr[12..16].try_into().unwrap());
        if uncompressed_len == 0 || uncompressed_len > self.header.max_chunk_size {
            return Err(Error::LimitExceeded(
                "chunk uncompressed_len exceeds max_chunk_size",
            ));
        }

        let payload_len = u32::from_le_bytes(hdr[16..20].try_into().unwrap());
        if codec_id == CodecId::Raw {
            if payload_len != uncompressed_len {
                return Err(Error::MalformedFormat(
                    "RAW payload_len must equal uncompressed_len",
                ));
            }
        } else if payload_len == 0 || payload_len >= uncompressed_len {
            return Err(Error::MalformedFormat(
                "non-RAW payload_len must be strictly less than uncompressed_len",
            ));
        }

        let cp_len = u16::from_le_bytes(hdr[20..22].try_into().unwrap());
        let tp_len = u16::from_le_bytes(hdr[22..24].try_into().unwrap());
        if cp_len > MAX_PARAMS_CEILING || tp_len > MAX_PARAMS_CEILING {
            return Err(Error::LimitExceeded("chunk parameter length exceeds limit"));
        }

        let next_total = self
            .total_uncompressed
            .checked_add(u64::from(uncompressed_len))
            .ok_or(Error::LimitExceeded("total_uncompressed overflow"))?;
        if let Some(max_out) = self.limits.max_total_output {
            if next_total > max_out {
                return Err(Error::LimitExceeded(
                    "total output exceeds max_total_output",
                ));
            }
        }

        let mut codec_params = vec![0u8; cp_len as usize];
        let mut transform_params = vec![0u8; tp_len as usize];
        let mut payload = vec![0u8; payload_len as usize];
        read_exact_or_truncated(&mut self.reader, &mut codec_params)?;
        read_exact_or_truncated(&mut self.reader, &mut transform_params)?;
        read_exact_or_truncated(&mut self.reader, &mut payload)?;

        let mut crc_buf = [0u8; 4];
        read_exact_or_truncated(&mut self.reader, &mut crc_buf)?;
        let expected_crc = u32::from_le_bytes(crc_buf);

        let mut crc = crc32c::crc32c(&hdr);
        crc = crc32c::crc32c_append(crc, &codec_params);
        crc = crc32c::crc32c_append(crc, &transform_params);
        crc = crc32c::crc32c_append(crc, &payload);
        if crc != expected_crc {
            return Err(Error::ChecksumMismatch("chunk record"));
        }

        self.sequence += 1;
        self.total_uncompressed = next_total;
        self.total_payload_bytes = self
            .total_payload_bytes
            .checked_add(u64::from(payload_len))
            .ok_or(Error::LimitExceeded("total_payload_bytes overflow"))?;

        let record_bytes =
            24u64 + u64::from(cp_len) + u64::from(tp_len) + u64::from(payload_len) + 4;
        self.total_stream_bytes = self
            .total_stream_bytes
            .checked_add(record_bytes)
            .ok_or(Error::LimitExceeded("total_stream_bytes overflow"))?;

        Ok(ChunkRecord {
            sequence,
            codec_id,
            transform_id,
            uncompressed_len,
            codec_params,
            transform_params,
            payload,
        })
    }

    fn read_index_record(&mut self) -> Result<()> {
        let mut hdr = [0u8; 12];
        hdr[0] = RECORD_INDEX;
        read_exact_or_truncated(&mut self.reader, &mut hdr[1..])?;
        if hdr[1..4] != [0, 0, 0] {
            return Err(Error::UnsupportedFeature("non-zero INDEX reserved bytes"));
        }
        let entry_count = u64::from_le_bytes(hdr[4..12].try_into().unwrap());
        if entry_count != self.sequence {
            return Err(Error::MalformedFormat(
                "INDEX entry_count does not match chunk count",
            ));
        }

        let entries_bytes = usize::try_from(
            entry_count
                .checked_mul(16)
                .ok_or(Error::LimitExceeded("INDEX size overflow"))?,
        )
        .map_err(|_| Error::LimitExceeded("INDEX size exceeds addressable memory"))?;

        let mut entries = vec![0u8; entries_bytes];
        read_exact_or_truncated(&mut self.reader, &mut entries)?;

        let mut crc_buf = [0u8; 4];
        read_exact_or_truncated(&mut self.reader, &mut crc_buf)?;
        let expected_crc = u32::from_le_bytes(crc_buf);
        let crc = crc32c::crc32c_append(crc32c::crc32c(&hdr), &entries);
        if crc != expected_crc {
            return Err(Error::ChecksumMismatch("INDEX record"));
        }

        self.total_stream_bytes = self
            .total_stream_bytes
            .checked_add(12 + entries_bytes as u64 + 4)
            .ok_or(Error::LimitExceeded("total_stream_bytes overflow"))?;
        Ok(())
    }

    fn read_end_and_trailer(&mut self) -> Result<()> {
        let mut fixed = [0u8; 28];
        fixed[0] = RECORD_END;
        read_exact_or_truncated(&mut self.reader, &mut fixed[1..])?;

        let end_flags = fixed[1];
        if end_flags & !(END_FLAG_DIGEST_PRESENT | END_FLAG_INDEX_PRESENT) != 0 {
            return Err(Error::UnsupportedFeature("unknown END flag"));
        }
        if fixed[2..4] != [0, 0] {
            return Err(Error::UnsupportedFeature("non-zero END reserved bytes"));
        }

        let digest_present = (end_flags & END_FLAG_DIGEST_PRESENT) != 0;
        let header_digest = (self.header.header_flags & FLAG_CONTENT_DIGEST) != 0;
        if digest_present != header_digest {
            return Err(Error::MalformedFormat(
                "END DIGEST_PRESENT does not match header flag",
            ));
        }
        let index_present = (end_flags & END_FLAG_INDEX_PRESENT) != 0;
        if index_present != self.index_seen {
            return Err(Error::MalformedFormat(
                "END INDEX_PRESENT does not match stream records",
            ));
        }

        let chunk_count = u64::from_le_bytes(fixed[4..12].try_into().unwrap());
        if chunk_count != self.sequence {
            return Err(Error::MalformedFormat("END chunk_count mismatch"));
        }
        let total_uncompressed = u64::from_le_bytes(fixed[12..20].try_into().unwrap());
        if total_uncompressed != self.total_uncompressed {
            return Err(Error::MalformedFormat("END total_uncompressed mismatch"));
        }
        if let Some(declared) = self.header.declared_original_size {
            if declared != total_uncompressed {
                return Err(Error::MalformedFormat(
                    "declared_original_size does not match END total_uncompressed",
                ));
            }
        }

        let mut crc = crc32c::crc32c(&fixed);
        let mut expected_end_len: u32 = 32;
        if digest_present {
            let mut digest = [0u8; 32];
            read_exact_or_truncated(&mut self.reader, &mut digest)?;
            crc = crc32c::crc32c_append(crc, &digest);
            self.end_digest = Some(digest);
            expected_end_len += 32;
        }

        let mut crc_buf = [0u8; 4];
        read_exact_or_truncated(&mut self.reader, &mut crc_buf)?;
        if crc != u32::from_le_bytes(crc_buf) {
            return Err(Error::ChecksumMismatch("END record"));
        }

        let mut trailer = [0u8; 8];
        read_exact_or_truncated(&mut self.reader, &mut trailer)?;
        let end_len = u32::from_le_bytes(trailer[0..4].try_into().unwrap());
        if end_len != expected_end_len {
            return Err(Error::MalformedFormat("trailer end_record_len mismatch"));
        }
        if trailer[4..8] != END_MAGIC {
            return Err(Error::MalformedFormat("invalid trailer end_magic"));
        }

        let mut extra = [0u8; 1];
        if self.reader.read(&mut extra)? != 0 {
            return Err(Error::MalformedFormat("trailing bytes after NXC trailer"));
        }

        self.total_stream_bytes = self
            .total_stream_bytes
            .checked_add(u64::from(expected_end_len) + 8)
            .ok_or(Error::LimitExceeded("total_stream_bytes overflow"))?;
        Ok(())
    }
}

fn read_exact_or_truncated<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<()> {
    match reader.read_exact(buf) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => Err(Error::Truncated),
        Err(err) => Err(Error::Io(err)),
    }
}

fn read_metadata<R: Read>(reader: &mut R, len: usize) -> Result<Vec<MetadataEntry>> {
    if len < 4 {
        return Err(Error::MalformedFormat(
            "metadata_length too small for CRC32C",
        ));
    }
    let mut buf = vec![0u8; len];
    read_exact_or_truncated(reader, &mut buf)?;

    let (body, crc_bytes) = buf.split_at(len - 4);
    let expected_crc = u32::from_le_bytes(crc_bytes.try_into().unwrap());
    if crc32c::crc32c(body) != expected_crc {
        return Err(Error::ChecksumMismatch("metadata block"));
    }

    let mut entries = Vec::new();
    let mut seen_tags = HashSet::new();
    let mut pos = 0;
    while pos < body.len() {
        if body.len() - pos < 4 {
            return Err(Error::MalformedFormat("truncated metadata TLV header"));
        }
        let tag = u16::from_le_bytes([body[pos], body[pos + 1]]);
        let val_len = u16::from_le_bytes([body[pos + 2], body[pos + 3]]) as usize;
        pos += 4;
        if val_len > MAX_METADATA_VALUE_LEN || body.len() - pos < val_len {
            return Err(Error::MalformedFormat("invalid metadata TLV length"));
        }
        if !seen_tags.insert(tag) {
            return Err(Error::MalformedFormat("duplicate metadata tag"));
        }
        let value = body[pos..pos + val_len].to_vec();
        pos += val_len;

        validate_metadata_entry(tag, &value)?;
        entries.push(MetadataEntry { tag, value });
    }
    Ok(entries)
}

fn validate_metadata_entry(tag: u16, value: &[u8]) -> Result<()> {
    match tag {
        TAG_ORIGINAL_NAME => {
            if value.len() > 255 {
                return Err(Error::MalformedFormat("original_name exceeds 255 bytes"));
            }
            let s = std::str::from_utf8(value)
                .map_err(|_| Error::MalformedFormat("original_name is not valid UTF-8"))?;
            if s.contains('/') || s.contains('\\') {
                return Err(Error::MalformedFormat(
                    "original_name must not contain path separators",
                ));
            }
        }
        TAG_MEDIA_HINT | TAG_CREATOR | TAG_PROFILE => {
            std::str::from_utf8(value)
                .map_err(|_| Error::MalformedFormat("metadata string is not valid UTF-8"))?;
        }
        _ if (tag & TAG_MANDATORY_BIT) != 0 => {
            return Err(Error::UnsupportedFeature("unknown mandatory metadata tag"));
        }
        _ => {}
    }
    Ok(())
}

/// Reads and validates the INDEX record from the end of a seekable NXC stream.
pub fn read_index<R: Read + Seek>(mut reader: R, limits: &Limits) -> Result<Vec<IndexEntry>> {
    limits.validate()?;

    let file_len = reader.seek(SeekFrom::End(0))?;
    if file_len < 40 {
        return Err(Error::Truncated);
    }

    reader.seek(SeekFrom::End(-8))?;
    let mut trailer = [0u8; 8];
    read_exact_or_truncated(&mut reader, &mut trailer)?;
    if trailer[4..8] != END_MAGIC {
        return Err(Error::MalformedFormat("invalid trailer end_magic"));
    }
    let end_len = u32::from_le_bytes(trailer[0..4].try_into().unwrap());
    if end_len != 32 && end_len != 64 {
        return Err(Error::MalformedFormat("invalid END record length"));
    }

    let end_start = file_len
        .checked_sub(8 + u64::from(end_len))
        .ok_or(Error::Truncated)?;
    reader.seek(SeekFrom::Start(end_start))?;
    let mut end_buf = vec![0u8; end_len as usize];
    read_exact_or_truncated(&mut reader, &mut end_buf)?;
    if end_buf[0] != RECORD_END {
        return Err(Error::MalformedFormat("expected END record before trailer"));
    }
    let expected_end_crc = u32::from_le_bytes(end_buf[end_buf.len() - 4..].try_into().unwrap());
    if crc32c::crc32c(&end_buf[..end_buf.len() - 4]) != expected_end_crc {
        return Err(Error::ChecksumMismatch("END record"));
    }

    let end_flags = end_buf[1];
    if (end_flags & END_FLAG_INDEX_PRESENT) == 0 {
        return Err(Error::MalformedFormat("stream does not contain an INDEX"));
    }

    let chunk_count = u64::from_le_bytes(end_buf[4..12].try_into().unwrap());
    let index_offset = u64::from_le_bytes(end_buf[20..28].try_into().unwrap());

    let entries_bytes = usize::try_from(
        chunk_count
            .checked_mul(16)
            .ok_or(Error::LimitExceeded("INDEX size overflow"))?,
    )
    .map_err(|_| Error::LimitExceeded("INDEX size exceeds addressable memory"))?;
    if entries_bytes > limits.memory_budget {
        return Err(Error::LimitExceeded("INDEX exceeds memory_budget"));
    }

    reader.seek(SeekFrom::Start(index_offset))?;
    let mut idx_hdr = [0u8; 12];
    read_exact_or_truncated(&mut reader, &mut idx_hdr)?;
    if idx_hdr[0] != RECORD_INDEX || idx_hdr[1..4] != [0, 0, 0] {
        return Err(Error::MalformedFormat(
            "invalid INDEX record at index_offset",
        ));
    }
    let entry_count = u64::from_le_bytes(idx_hdr[4..12].try_into().unwrap());
    if entry_count != chunk_count {
        return Err(Error::MalformedFormat("INDEX entry_count mismatch"));
    }

    let mut raw_entries = vec![0u8; entries_bytes];
    read_exact_or_truncated(&mut reader, &mut raw_entries)?;
    let mut crc_buf = [0u8; 4];
    read_exact_or_truncated(&mut reader, &mut crc_buf)?;
    let expected_crc = u32::from_le_bytes(crc_buf);
    if crc32c::crc32c_append(crc32c::crc32c(&idx_hdr), &raw_entries) != expected_crc {
        return Err(Error::ChecksumMismatch("INDEX record"));
    }

    let mut entries = Vec::with_capacity(entry_count as usize);
    for chunk in raw_entries.chunks_exact(16) {
        entries.push(IndexEntry {
            record_offset: u64::from_le_bytes(chunk[0..8].try_into().unwrap()),
            record_len: u32::from_le_bytes(chunk[8..12].try_into().unwrap()),
            uncompressed_len: u32::from_le_bytes(chunk[12..16].try_into().unwrap()),
        });
    }
    Ok(entries)
}

/// Reads and validates a single CHUNK record at `entry.record_offset` from a seekable stream.
pub fn read_chunk_at<R: Read + Seek>(
    mut reader: R,
    entry: &IndexEntry,
    expected_sequence: u64,
    limits: &Limits,
) -> Result<ChunkRecord> {
    limits.validate()?;
    if entry.uncompressed_len == 0 || entry.uncompressed_len > limits.max_chunk_size {
        return Err(Error::LimitExceeded(
            "INDEX entry uncompressed_len exceeds max_chunk_size",
        ));
    }

    reader.seek(SeekFrom::Start(entry.record_offset))?;
    let mut hdr = [0u8; 24];
    read_exact_or_truncated(&mut reader, &mut hdr)?;
    if hdr[0] != RECORD_CHUNK || hdr[3] != 0 {
        return Err(Error::MalformedFormat(
            "invalid CHUNK record at index offset",
        ));
    }

    let codec_id = CodecId::try_from(hdr[1])?;
    let transform_id = TransformId::try_from(hdr[2])?;
    let sequence = u64::from_le_bytes(hdr[4..12].try_into().unwrap());
    let uncompressed_len = u32::from_le_bytes(hdr[12..16].try_into().unwrap());
    let payload_len = u32::from_le_bytes(hdr[16..20].try_into().unwrap());
    let cp_len = u16::from_le_bytes(hdr[20..22].try_into().unwrap());
    let tp_len = u16::from_le_bytes(hdr[22..24].try_into().unwrap());

    if sequence != expected_sequence || uncompressed_len != entry.uncompressed_len {
        return Err(Error::MalformedFormat("CHUNK does not match INDEX entry"));
    }
    if codec_id == CodecId::Raw {
        if payload_len != uncompressed_len {
            return Err(Error::MalformedFormat(
                "RAW payload_len must equal uncompressed_len",
            ));
        }
    } else if payload_len == 0 || payload_len >= uncompressed_len {
        return Err(Error::MalformedFormat(
            "non-RAW payload_len must be strictly less than uncompressed_len",
        ));
    }
    if cp_len > MAX_PARAMS_CEILING || tp_len > MAX_PARAMS_CEILING {
        return Err(Error::LimitExceeded("chunk parameter length exceeds limit"));
    }
    let actual_record_len =
        24u64 + u64::from(cp_len) + u64::from(tp_len) + u64::from(payload_len) + 4;
    if actual_record_len != u64::from(entry.record_len) {
        return Err(Error::MalformedFormat("CHUNK record_len mismatch"));
    }

    let mut codec_params = vec![0u8; cp_len as usize];
    let mut transform_params = vec![0u8; tp_len as usize];
    let mut payload = vec![0u8; payload_len as usize];
    read_exact_or_truncated(&mut reader, &mut codec_params)?;
    read_exact_or_truncated(&mut reader, &mut transform_params)?;
    read_exact_or_truncated(&mut reader, &mut payload)?;

    let mut crc_buf = [0u8; 4];
    read_exact_or_truncated(&mut reader, &mut crc_buf)?;
    let mut crc = crc32c::crc32c(&hdr);
    crc = crc32c::crc32c_append(crc, &codec_params);
    crc = crc32c::crc32c_append(crc, &transform_params);
    crc = crc32c::crc32c_append(crc, &payload);
    if crc != u32::from_le_bytes(crc_buf) {
        return Err(Error::ChecksumMismatch("chunk record"));
    }

    Ok(ChunkRecord {
        sequence,
        codec_id,
        transform_id,
        uncompressed_len,
        codec_params,
        transform_params,
        payload,
    })
}
