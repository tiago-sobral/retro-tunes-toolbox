#[derive(Debug, thiserror::Error)]
pub enum RipError {
    #[error("no optical drive with an audio CD was found")]
    NoDisc,

    #[error("drive I/O error: {0}")]
    Drive(String),

    #[error("unreadable sector at LBA {lba} after {attempts} attempts: {reason}")]
    UnreadableSector {
        lba: u32,
        attempts: u32,
        reason: String,
    },

    #[error("invalid table of contents: {0}")]
    Toc(String),

    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),

    #[error("metadata not found")]
    MetadataNotFound,

    #[error("encode error: {0}")]
    Encode(String),

    #[error("tagging error: {0}")]
    Tag(String),

    #[error("file error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, RipError>;

impl From<cdtoc::TocError> for RipError {
    fn from(value: cdtoc::TocError) -> Self {
        RipError::Toc(value.to_string())
    }
}

impl From<lofty::error::FileEncodingError> for RipError {
    fn from(value: lofty::error::FileEncodingError) -> Self {
        RipError::Tag(value.to_string())
    }
}
