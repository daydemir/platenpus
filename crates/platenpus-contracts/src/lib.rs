#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod assertion;
mod capture;
mod density;
mod digest;
mod edtf;
mod evaluation;
mod export;
mod geometry;
mod range;
mod render;
mod scalar;

pub use assertion::{
    AssertedBy, AssertionKey, AssertionRecord, AssertionState, AssertionSubject, AssertionValue,
    Evidence, EvidenceSide, FieldName, LiteralText, Provenance, SubjectKind,
};
pub use capture::{
    AcquisitionKind, ActualSettings, AssetDigestRef, Backend, BitDepth, CaptureRecord,
    ChannelOrder, ChannelPlane, CompletionState, ContainerBitDepth, Device, DimensionsPx,
    ExifOrientation, MediaSource, PhysicalSide, PlaneRole, RequestedSettings, TransferFunction,
    Transport,
};
pub use density::relative_optical_density;
pub use digest::Sha256Digest;
pub use edtf::{EdtfDate, EdtfPrecision, EdtfQualifier};
pub use evaluation::{
    ClimbName, CorpusSplit, CostAndTime, Decision, EvalGateResult, EvalStratumScore,
    EvaluationRunRecord, GateName, HostEnvironment, SampleUnit, Scores,
};
pub use export::{
    BackHandling, Destination, DestinationKind, ExportIntentAndReceipt, FieldOutcome,
    FieldProjectionPolicy, FieldTarget, ItemRevisionRefs, ReceiptStatus, SideSelection,
    TzInferenceRule,
};
pub use geometry::{
    BackAssociation, BackStatus, BoundsPx, CandidateAlternative, CaptureDigestRef, CoordinateSpace,
    FlipModel, FrontRegion, ItemGeometryRecord, ItemKind, Matrix3x3, OutputDimensions, PointPx,
    RectF64, RetainedBorderIntent, ReviewState,
};
pub use range::{
    Correlation, Finite, Latitude, Longitude, NonNegativeFinite, OpenUnitInterval, PositiveFinite,
    UnitInterval,
};
pub use render::{
    ColorimetricIntent, DensityFormula, FilmPhysics, ImmutableOriginalRef, IrBailoutReason,
    IrRegistration, Operation, OutputArtifacts, Polarity, RenderRepairRecord, RepairSafety,
    StockMedium, UserOverrideKind, WorkingSpace,
};
pub use scalar::{
    AttemptId, BaselineId, BatchId, Contract, ContractError, CorpusId, Field, GitSha,
    LogicalItemId, MetricName, NonBlankText, PersonId, ProducerVersion, RecordId,
    RelativeAssetPath, Revision, UtcTimestamp,
};
