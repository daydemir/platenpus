#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod accounting;
mod back;
pub mod destinations;
mod error;
mod http;
pub mod pipeline;
pub mod xmp;

pub use accounting::{ProjectedMetadata, field_outcomes_for};
pub use destinations::{ApiToken, ExportDestination, HttpEndpoint};
pub use error::{ExportError, ExportErrorKind};
pub use pipeline::{ExportReport, ExportRequest, export_item, list_receipts};
pub use xmp::{FaceRegion, Gps, XmpMetadata, parse_xmp, render_xmp};
