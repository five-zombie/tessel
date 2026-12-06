use thiserror::Error;

#[derive(Debug, Error)]
pub enum IoError {
    #[error("I/O error: {0}")]
    Fs(#[from] std::io::Error),

    #[error("image encoding error: {0}")]
    Image(#[from] image::ImageError),

    #[error("GIF encoding error: {0}")]
    Gif(#[from] gif::EncodingError),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("MessagePack encoding error: {0}")]
    MsgPackEncode(#[from] rmp_serde::encode::Error),

    #[error("MessagePack decoding error: {0}")]
    MsgPackDecode(#[from] rmp_serde::decode::Error),

    #[error("ZIP archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("canvas or scene has no geometry to export")]
    EmptyCanvas,

    #[error("invalid image dimensions ({0}x{1})")]
    InvalidDimensions(u32, u32),

    #[error("invalid file format: {0}")]
    InvalidFormat(String),

    #[error("legacy .tessel v{schema_version} (ZIP+JSON) archive is not supported by the modular v3 loader; run the Tessel Converter first")]
    LegacyFormatRequiresConverter { schema_version: u32 },

    #[error("invalid modular bundle layout: {0}")]
    InvalidBundleLayout(String),

    #[error("type_file violation in '{group_path}' ({type_file}): {detail}")]
    GroupTypeViolation {
        group_path: String,
        type_file: String,
        detail: String,
    },

    #[error("cannot import a .tesselstudio bundle inside another .tesselstudio workspace: '{0}'")]
    UnsupportedNestedStudioImport(String),

    #[error("core scene error: {0}")]
    Core(#[from] tessel_core::CoreError),

    #[error("unsupported project schema version {0}; please update Tessel")]
    UnsupportedSchemaVersion(u32),

    #[error("export path denied: {0}")]
    ExportPathDenied(String),

    #[error("WORKSPACE_ACCESS_DENIED: {0}")]
    WorkspaceAccessDenied(String),

    #[error("payload exceeds safety limit: {0}")]
    PayloadTooLarge(String),
}
