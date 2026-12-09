use thiserror::Error;

#[derive(Debug, Error)]
pub enum PsdImportError {
    #[error("The file is not a Photoshop PSD or PSB document")]
    NotPsd,
    #[error("Failed to read PSD file: {0}")]
    Parse(#[from] psd_format::PsdError),
    #[error("Import cancelled")]
    Cancelled,
    #[error("Document size {width}×{height} exceeds the {max} px limit")]
    UnsupportedDimension { width: u32, height: u32, max: u32 },
    #[error("Document has {count} layers, exceeding the {max} layer limit")]
    UnsupportedLayerCount { count: usize, max: usize },
    #[error("Unsupported bit depth: {0}-bit")]
    UnsupportedDepth(u16),
    #[error("Unsupported color mode: {0}")]
    UnsupportedColorMode(String),
    #[error("CMYK documents without an embedded color profile cannot be imported")]
    UntaggedCmyk,
    #[error("Unsupported or invalid color profile: {0}")]
    UnsupportedColorProfile(String),
    #[error("Document exceeds the available memory budget ({estimated_bytes} bytes estimated, {budget_bytes} bytes available)")]
    MemoryLimitExceeded { estimated_bytes: u64, budget_bytes: u64 },
    #[error("{}", layer_core::package::storage_budget::STORAGE_UNAVAILABLE)]
    StorageUnavailable,
    #[error("Open Photoshop files as a drawing, or drop them on Drawings to import them.")]
    NoMergedImage,
    #[error("Imported document failed validation: {0}")]
    DocumentValidation(String),
    #[error("I/O error while reading PSD: {0}")]
    Io(String),
}
