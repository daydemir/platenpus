#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod ir;
pub mod physics;
pub mod pipeline;

use platenpus_contracts::{ContractError, LogicalItemId, Sha256Digest};
use sha2::{Digest, Sha256};

pub use ir::{IrOptions, IrRepair, repair_ir};
pub use physics::FilmPhysicsInput;
pub use pipeline::{RenderReport, RenderRequest, render_item};

pub type Rgb16Image = image::ImageBuffer<image::Rgb<u16>, Vec<u16>>;
pub type Ir16Image = image::ImageBuffer<image::Luma<u16>, Vec<u16>>;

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
}

pub(crate) fn digest(bytes: &[u8]) -> Sha256Digest {
    Sha256Digest::from_bytes(Sha256::digest(bytes).into())
}
