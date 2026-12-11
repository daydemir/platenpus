use platenpus_contracts::{ContractError, LogicalItemId, NonBlankText, RecordId};
use platenpus_core::CoreError;
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum EnrichError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("model {0} requires a permissive open-source license")]
    DisallowedModelLicense(NonBlankText),
    #[error("model {0} must run locally without network access")]
    NetworkModelForbidden(NonBlankText),
    #[error("model {0} is not in the built-in registry")]
    UnknownModel(NonBlankText),
    #[error("model {0} does not match the registered digest or required role")]
    ModelMismatch(NonBlankText),
    #[error("an automated assertion must be suggested")]
    AutoConfirmForbidden,
    #[error("an automated assertion requires capture evidence")]
    MissingEvidence,
    #[error("capture {0} is missing or does not match the evidence side or item")]
    InvalidEvidenceCapture(RecordId),
    #[error("item {0} does not exist in the archive")]
    ItemNotFound(LogicalItemId),
    #[error("assertion {0} is not a current head")]
    AssertionNotFound(RecordId),
    #[error("assertion {assertion_id} has a confirmed or rejected head")]
    ConfirmedHead { assertion_id: RecordId },
    #[error("assertion {0} has reached the maximum revision")]
    RevisionOverflow(RecordId),
    #[error("face {0} has an empty, nonfinite, zero-norm or mismatched embedding")]
    InvalidEmbedding(RecordId),
    #[error("face {0} is listed more than once for the same item")]
    DuplicateFace(RecordId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrichErrorKind {
    Core,
    Contract,
    Json,
    DisallowedModelLicense,
    NetworkModelForbidden,
    UnknownModel,
    ModelMismatch,
    AutoConfirmForbidden,
    MissingEvidence,
    InvalidEvidenceCapture,
    ItemNotFound,
    AssertionNotFound,
    ConfirmedHead,
    RevisionOverflow,
    InvalidEmbedding,
    DuplicateFace,
}

impl EnrichError {
    pub const fn kind(&self) -> EnrichErrorKind {
        use EnrichErrorKind as Kind;
        match self {
            Self::Core(_) => Kind::Core,
            Self::Contract(_) => Kind::Contract,
            Self::Json(_) => Kind::Json,
            Self::DisallowedModelLicense(_) => Kind::DisallowedModelLicense,
            Self::NetworkModelForbidden(_) => Kind::NetworkModelForbidden,
            Self::UnknownModel(_) => Kind::UnknownModel,
            Self::ModelMismatch(_) => Kind::ModelMismatch,
            Self::AutoConfirmForbidden => Kind::AutoConfirmForbidden,
            Self::MissingEvidence => Kind::MissingEvidence,
            Self::InvalidEvidenceCapture(_) => Kind::InvalidEvidenceCapture,
            Self::ItemNotFound(_) => Kind::ItemNotFound,
            Self::AssertionNotFound(_) => Kind::AssertionNotFound,
            Self::ConfirmedHead { .. } => Kind::ConfirmedHead,
            Self::RevisionOverflow(_) => Kind::RevisionOverflow,
            Self::InvalidEmbedding(_) => Kind::InvalidEmbedding,
            Self::DuplicateFace(_) => Kind::DuplicateFace,
        }
    }
}
