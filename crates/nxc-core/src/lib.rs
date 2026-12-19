//! Shared types, errors, limits, and codec/transform traits for NexaCompress.

#![forbid(unsafe_code)]

use std::fmt;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Maximum uncompressed chunk size permitted by the NXC format (64 MiB).
pub const MAX_CHUNK_CEILING: u32 = 64 * 1024 * 1024;

/// Maximum metadata block size permitted by the NXC format.
pub const MAX_METADATA_CEILING: u32 = 65_540;

/// Maximum codec or transform parameter length permitted by the NXC format.
pub const MAX_PARAMS_CEILING: u16 = 256;

/// Convenience result alias using [`enum@Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Structured errors shared across the NexaCompress workspace.
#[derive(Debug)]
pub enum Error {
    /// Underlying I/O failure.
    Io(io::Error),
    /// Input does not start with the NXC magic bytes.
    InvalidMagic,
    /// Container format version is not supported.
    UnsupportedVersion {
        /// Incompatible major format version.
        major: u16,
        /// Compatible minor format revision.
        minor: u16,
    },
    /// Header, metadata, or record framing is malformed.
    MalformedFormat(&'static str),
    /// An unknown mandatory flag, tag, codec, transform, or record type was encountered.
    UnsupportedFeature(&'static str),
    /// Stream ended before the mandatory END record and trailer.
    Truncated,
    /// Record CRC32C or content BLAKE3 digest did not match.
    ChecksumMismatch(&'static str),
    /// A configured resource or format limit was exceeded.
    LimitExceeded(&'static str),
    /// Codec payload is invalid or does not decode to the declared length.
    InvalidCodecStream(&'static str),
    /// Operation was cancelled before completion.
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::InvalidMagic => write!(f, "invalid NXC magic bytes"),
            Self::UnsupportedVersion { major, minor } => {
                write!(f, "unsupported NXC format version {major}.{minor}")
            }
            Self::MalformedFormat(msg) => write!(f, "malformed format: {msg}"),
            Self::UnsupportedFeature(msg) => write!(f, "unsupported mandatory feature: {msg}"),
            Self::Truncated => write!(f, "truncated NXC stream"),
            Self::ChecksumMismatch(what) => write!(f, "checksum mismatch: {what}"),
            Self::LimitExceeded(what) => write!(f, "limit exceeded: {what}"),
            Self::InvalidCodecStream(msg) => write!(f, "invalid codec stream: {msg}"),
            Self::Cancelled => write!(f, "operation cancelled"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Compression profile controlling the size-versus-CPU trade-off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    /// Favor throughput and minimal analysis.
    Fast,
    /// Default compromise between size, speed, and resource use.
    #[default]
    Balanced,
    /// Spend more computation for smaller output within hard limits.
    Max,
}

/// Host resource policy controlling concurrency and memory budgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResourcePolicy {
    /// Conservative limits for shared or busy hosts.
    Low,
    /// Moderate defaults for general use.
    #[default]
    Normal,
    /// Higher concurrency when explicitly permitted by host limits.
    High,
}

/// Cooperative cancellation token shared across pipeline stages.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    /// Creates an active (non-cancelled) token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Signals cancellation.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Returns `true` if cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Hard resource limits enforced during encoding and decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Maximum uncompressed bytes per chunk (1 ..= 64 MiB).
    pub max_chunk_size: u32,
    /// Maximum metadata block size in bytes (0 ..= 65_540).
    pub max_metadata_size: u32,
    /// Maximum total uncompressed output bytes (`None` means unbounded).
    pub max_total_output: Option<u64>,
    /// Maximum accounted memory budget in bytes.
    pub memory_budget: usize,
    /// Maximum worker threads.
    pub max_workers: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_chunk_size: MAX_CHUNK_CEILING,
            max_metadata_size: MAX_METADATA_CEILING,
            max_total_output: None,
            memory_budget: 128 * 1024 * 1024,
            max_workers: 1,
        }
    }
}

impl Limits {
    /// Derives default limits for a [`ResourcePolicy`] from effective host parallelism.
    pub fn for_policy(policy: ResourcePolicy) -> Self {
        let avail = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        match policy {
            ResourcePolicy::Low => Self {
                memory_budget: 16 * 1024 * 1024,
                max_workers: 1,
                ..Self::default()
            },
            ResourcePolicy::Normal => Self {
                memory_budget: 128 * 1024 * 1024,
                max_workers: (avail / 2).max(1),
                ..Self::default()
            },
            ResourcePolicy::High => Self {
                memory_budget: 512 * 1024 * 1024,
                max_workers: avail,
                ..Self::default()
            },
        }
    }

    /// Validates that configured limits respect NXC format ceilings and non-zero minimums.
    pub fn validate(&self) -> Result<()> {
        if self.max_chunk_size == 0 || self.max_chunk_size > MAX_CHUNK_CEILING {
            return Err(Error::LimitExceeded("max_chunk_size out of range"));
        }
        if self.max_metadata_size > MAX_METADATA_CEILING {
            return Err(Error::LimitExceeded(
                "max_metadata_size exceeds format ceiling",
            ));
        }
        if self.memory_budget == 0 {
            return Err(Error::LimitExceeded("memory_budget must be non-zero"));
        }
        if self.max_workers == 0 {
            return Err(Error::LimitExceeded("max_workers must be non-zero"));
        }
        Ok(())
    }
}

/// Codec identifiers defined by the NXC format specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CodecId {
    /// Uncompressed payload verbatim.
    Raw = 0,
    /// Run-length coding.
    Rle = 1,
    /// NXC-LZ dictionary tokens.
    NxcLz = 2,
    /// NXC-LZ tokens with canonical Huffman entropy coding.
    NxcLzHuffman = 3,
    /// NXC-LZ tokens with rANS entropy coding.
    NxcLzRans = 4,
    /// Order-0 canonical Huffman over bytes.
    Huffman = 5,
}

impl TryFrom<u8> for CodecId {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self> {
        match value {
            0 => Ok(Self::Raw),
            1 => Ok(Self::Rle),
            2 => Ok(Self::NxcLz),
            3 => Ok(Self::NxcLzHuffman),
            4 => Ok(Self::NxcLzRans),
            5 => Ok(Self::Huffman),
            _ => Err(Error::UnsupportedFeature("unknown codec id")),
        }
    }
}

/// Reversible transform identifiers defined by the NXC format specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TransformId {
    /// Identity transform.
    None = 0,
    /// Modular integer delta transform.
    Delta = 1,
    /// Fixed-width byte shuffle.
    ByteShuffle = 2,
    /// Fixed-width bit shuffle.
    BitShuffle = 3,
}

impl TryFrom<u8> for TransformId {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self> {
        match value {
            0 => Ok(Self::None),
            1 => Ok(Self::Delta),
            2 => Ok(Self::ByteShuffle),
            3 => Ok(Self::BitShuffle),
            _ => Err(Error::UnsupportedFeature("unknown transform id")),
        }
    }
}

/// Interface implemented by every NXC chunk codec.
pub trait Codec: Send + Sync {
    /// Returns the format identifier for this codec.
    fn id(&self) -> CodecId;

    /// Encodes `input` into `out`, returning the codec parameter bytes if any.
    fn encode(&self, input: &[u8], out: &mut Vec<u8>) -> Result<Vec<u8>>;

    /// Decodes `payload` into `out`, which must produce `expected_len` bytes.
    fn decode(
        &self,
        payload: &[u8],
        params: &[u8],
        expected_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<()>;
}

/// Interface implemented by every reversible pre-coding transform.
pub trait Transform: Send + Sync {
    /// Returns the format identifier for this transform.
    fn id(&self) -> TransformId;

    /// Applies the forward length-preserving transform.
    fn forward(&self, input: &[u8], params: &[u8], out: &mut Vec<u8>) -> Result<()>;

    /// Applies the inverse length-preserving transform.
    fn inverse(&self, input: &[u8], params: &[u8], out: &mut Vec<u8>) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_limits_are_valid() {
        assert!(Limits::default().validate().is_ok());
    }

    #[test]
    fn limits_reject_invalid_bounds() {
        let mut l = Limits {
            max_chunk_size: 0,
            ..Limits::default()
        };
        assert!(matches!(l.validate(), Err(Error::LimitExceeded(_))));

        l.max_chunk_size = MAX_CHUNK_CEILING + 1;
        assert!(matches!(l.validate(), Err(Error::LimitExceeded(_))));

        l = Limits {
            max_metadata_size: MAX_METADATA_CEILING + 1,
            ..Limits::default()
        };
        assert!(matches!(l.validate(), Err(Error::LimitExceeded(_))));
    }

    #[test]
    fn codec_and_transform_ids_reject_unknown() {
        assert_eq!(CodecId::try_from(0).unwrap(), CodecId::Raw);
        assert_eq!(CodecId::try_from(5).unwrap(), CodecId::Huffman);
        assert!(matches!(
            CodecId::try_from(6),
            Err(Error::UnsupportedFeature(_))
        ));

        assert_eq!(TransformId::try_from(0).unwrap(), TransformId::None);
        assert_eq!(TransformId::try_from(3).unwrap(), TransformId::BitShuffle);
        assert!(matches!(
            TransformId::try_from(4),
            Err(Error::UnsupportedFeature(_))
        ));
    }
}
