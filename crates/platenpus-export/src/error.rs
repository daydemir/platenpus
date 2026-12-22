use platenpus_contracts::ContractError;
use platenpus_core::CoreError;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportErrorKind {
    Core,
    Contract,
    Io,
    InvalidPayload,
    InvalidXmp,
    MissingRender,
    UnconfirmedBackAssociation,
    InvalidProjection,
    AttemptConflict,
    DestinationConflict,
    InvalidEndpoint,
    InvalidCredential,
    BackendUnavailable,
    Transport,
    Rejected,
    ReconciliationUnavailable,
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error("export file operation failed")]
    Io(#[from] std::io::Error),
    #[error("invalid or corrupt retained export payload")]
    InvalidPayload,
    #[error("invalid XMP packet")]
    InvalidXmp,
    #[error("export requires a render for the current item geometry")]
    MissingRender,
    #[error(
        "the latest paired back is not confirmed; run `platenpus confirm-pair` for the exact current geometry revision, then re-render before exporting"
    )]
    UnconfirmedBackAssociation,
    #[error("the selected sides or metadata cannot be projected")]
    InvalidProjection,
    #[error("an export attempt already owns this destination and item projection")]
    AttemptConflict,
    #[error("the destination backend or existing content conflicts with this export")]
    DestinationConflict,
    #[error("expected a local HTTP origin without a path, query, or user information")]
    InvalidEndpoint,
    #[error("missing or invalid runtime credential, or credential detected in export data")]
    InvalidCredential,
    #[error("export backend unavailable")]
    BackendUnavailable,
    #[error("could not connect to the export backend")]
    Transport,
    #[error("export backend rejected the request (HTTP {0})")]
    Rejected(u16),
    #[error("export backend rejected the media item (Google Photos status {0})")]
    RejectedItem(i32),
    #[error("export backend could not establish whether the attempt exists")]
    ReconciliationUnavailable,
}

impl ExportError {
    pub const fn kind(&self) -> ExportErrorKind {
        use ExportErrorKind as Kind;
        match self {
            Self::Core(_) => Kind::Core,
            Self::Contract(_) => Kind::Contract,
            Self::Io(_) => Kind::Io,
            Self::InvalidPayload => Kind::InvalidPayload,
            Self::InvalidXmp => Kind::InvalidXmp,
            Self::MissingRender => Kind::MissingRender,
            Self::UnconfirmedBackAssociation => Kind::UnconfirmedBackAssociation,
            Self::InvalidProjection => Kind::InvalidProjection,
            Self::AttemptConflict => Kind::AttemptConflict,
            Self::DestinationConflict => Kind::DestinationConflict,
            Self::InvalidEndpoint => Kind::InvalidEndpoint,
            Self::InvalidCredential => Kind::InvalidCredential,
            Self::BackendUnavailable => Kind::BackendUnavailable,
            Self::Transport => Kind::Transport,
            Self::Rejected(_) | Self::RejectedItem(_) => Kind::Rejected,
            Self::ReconciliationUnavailable => Kind::ReconciliationUnavailable,
        }
    }
}
