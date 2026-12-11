use platenpus_contracts::{ContractError, LogicalItemId};
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum ColorError {
    #[error(transparent)]
    Core(#[from] platenpus_core::CoreError),
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error(transparent)]
    Image(#[from] image::ImageError),
    #[error(transparent)]
    Profile(#[from] moxcms::CmsError),
    #[error("item has no renderable front geometry: {0}")]
    MissingGeometry(LogicalItemId),
    #[error(
        "geometry must name source-raw coordinates, output dimensions and an invertible affine transform"
    )]
    InvalidGeometry,
    #[error("RGB and IR must be nonempty and have identical dimensions")]
    InvalidDimensions,
    #[error("each enabled fade survival must be greater than zero")]
    ZeroSurvival,
    #[error("H&D curve requires a nonnegative toe and a strictly greater shoulder")]
    InvalidPrintCurve,
    #[error("multiple enabled operations of the same kind")]
    DuplicateOperation,
    #[error("enabled operations must follow crosstalk, fade, then H&D print curve order")]
    OperationOrder,
    #[error("ICC input transforms are not implemented")]
    UnsupportedIccTransform,
    #[error("the IR correlation floor must be positive")]
    InvalidCorrelationFloor,
    #[error("protected region is outside the canonical image")]
    InvalidProtectedRegion,
    #[error("an IR plane must contain grayscale samples")]
    InvalidIrPlane,
    #[error("the negative must be captured in linear transmittance")]
    NonlinearNegative,
    #[error("the positive requires a known input transfer function")]
    UnknownTransfer,
    #[error(
        "input transfer declarations are only supported for unmeasured file ingests and must be known"
    )]
    InvalidInputTransfer,
    #[error("a negative requires an enabled H&D print curve")]
    MissingPrintCurve,
    #[error("an H&D print curve is unsupported for a positive")]
    UnsupportedPrintCurve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorErrorKind {
    Core,
    Contract,
    Image,
    Profile,
    MissingGeometry,
    InvalidGeometry,
    InvalidDimensions,
    ZeroSurvival,
    InvalidPrintCurve,
    DuplicateOperation,
    OperationOrder,
    UnsupportedIccTransform,
    InvalidCorrelationFloor,
    InvalidProtectedRegion,
    InvalidIrPlane,
    NonlinearNegative,
    UnknownTransfer,
    InvalidInputTransfer,
    MissingPrintCurve,
    UnsupportedPrintCurve,
}

impl ColorError {
    pub const fn kind(&self) -> ColorErrorKind {
        match self {
            Self::Core(_) => ColorErrorKind::Core,
            Self::Contract(_) => ColorErrorKind::Contract,
            Self::Image(_) => ColorErrorKind::Image,
            Self::Profile(_) => ColorErrorKind::Profile,
            Self::MissingGeometry(_) => ColorErrorKind::MissingGeometry,
            Self::InvalidGeometry => ColorErrorKind::InvalidGeometry,
            Self::InvalidDimensions => ColorErrorKind::InvalidDimensions,
            Self::ZeroSurvival => ColorErrorKind::ZeroSurvival,
            Self::InvalidPrintCurve => ColorErrorKind::InvalidPrintCurve,
            Self::DuplicateOperation => ColorErrorKind::DuplicateOperation,
            Self::OperationOrder => ColorErrorKind::OperationOrder,
            Self::UnsupportedIccTransform => ColorErrorKind::UnsupportedIccTransform,
            Self::InvalidCorrelationFloor => ColorErrorKind::InvalidCorrelationFloor,
            Self::InvalidProtectedRegion => ColorErrorKind::InvalidProtectedRegion,
            Self::InvalidIrPlane => ColorErrorKind::InvalidIrPlane,
            Self::NonlinearNegative => ColorErrorKind::NonlinearNegative,
            Self::UnknownTransfer => ColorErrorKind::UnknownTransfer,
            Self::InvalidInputTransfer => ColorErrorKind::InvalidInputTransfer,
            Self::MissingPrintCurve => ColorErrorKind::MissingPrintCurve,
            Self::UnsupportedPrintCurve => ColorErrorKind::UnsupportedPrintCurve,
        }
    }
}
