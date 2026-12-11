#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod error;
pub mod ir;
pub mod physics;
pub mod pipeline;

use platenpus_contracts::Sha256Digest;
use sha2::{Digest, Sha256};

pub use error::{ColorError, ColorErrorKind};
pub use ir::{IrOptions, IrRepair, repair_ir};
pub use physics::FilmPhysicsInput;
pub use pipeline::{RenderReport, RenderRequest, render_item};

pub type Rgb16Image = image::ImageBuffer<image::Rgb<u16>, Vec<u16>>;
pub type Ir16Image = image::ImageBuffer<image::Luma<u16>, Vec<u16>>;

pub(crate) fn digest(bytes: &[u8]) -> Sha256Digest {
    Sha256Digest::from_bytes(Sha256::digest(bytes).into())
}
