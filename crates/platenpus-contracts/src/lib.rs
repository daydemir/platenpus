#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod assertion;
mod capture;
mod density;
mod digest;
mod edtf;
mod evaluation;
mod export;
mod geometry;
mod render;
mod scalar;

pub use assertion::{
    AssertedBy, AssertionRecord, AssertionState, AssertionValue, Evidence, EvidenceSide, FieldName,
    PersonId, Provenance, SubjectKind,
};
pub use capture::{
    AcquisitionKind, ActualSettings, Backend, BitDepth, CaptureRecord, ChannelPlane,
    CompletionState, ContainerBitDepth, Device, DimensionsPx, ExifOrientation, MediaSource,
    PhysicalSide, PlaneRole, RequestedSettings, TransferFunction, Transport,
};
pub use density::relative_optical_density;
pub use digest::Sha256Digest;
pub use edtf::{EdtfDate, EdtfPrecision, Season};
pub use evaluation::{
    ClimbName, CorpusSplit, CostAndTime, Decision, EvaluationRunRecord, SampleUnit, Scores,
};
pub use export::{
    BackHandling, Destination, DestinationKind, ExportIntentAndReceipt, FieldOutcome,
    FieldProjectionPolicy, FieldTarget, ItemRevisionRefs, ReceiptStatus, SideSelection,
    TzInferenceRule,
};
pub use geometry::{
    AffineMatrix, BackAssociation, BackStatus, CandidateAlternative, CoordinateSpace, FlipModel,
    FrontRegion, ItemGeometryRecord, ItemKind, OutputDimensions, PointPx, PreservedInArchive,
    RetainedBorderIntent, ReviewState,
};
pub use render::{
    DensityFormula, FilmPhysics, ImmutableOriginalRef, IrRegistration, Operation, OutputArtifacts,
    Polarity, RenderRepairRecord, RepairSafety, StockMedium, WorkingSpace,
};
pub use scalar::{
    BatchId, Contract, ContractError, LogicalItemId, ProducerVersion, RecordId, Revision,
    SchemaVersion,
};
