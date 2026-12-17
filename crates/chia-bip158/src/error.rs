//! Error type for BIP-158 filter construction and decoding.

use std::fmt;

/// Errors that can occur while building or decoding a filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Bip158Error {
    EndOfData,
    NonCanonicalCompactSize,
    CompactSizeTooLarge,
    ExcessData,
    TooManyElements,
}

impl fmt::Display for Bip158Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::EndOfData => "VectorReader::read(): end of data",
            Self::NonCanonicalCompactSize => "non-canonical ReadCompactSize()",
            Self::CompactSizeTooLarge => "ReadCompactSize(): size too large",
            Self::ExcessData => "encoded_filter contains excess data",
            Self::TooManyElements => "N must be <= MAX_SIZE (2^25)",
        };
        f.write_str(message)
    }
}

impl std::error::Error for Bip158Error {}
