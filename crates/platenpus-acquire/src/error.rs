use platenpus_contracts::{
    BackStatus, BatchId, BitDepth, ContainerBitDepth, FlipModel, MediaSource, NonBlankText,
    PhysicalSide, RecordId, Revision, Transport,
};
use std::path::PathBuf;

use crate::escl::EsclColorMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EndpointFault {
    #[error("endpoint must start with http://")]
    MissingScheme,
    #[error("endpoint omits a host")]
    MissingHost,
    #[error("endpoint port is not a number")]
    InvalidPort,
    #[error("endpoint authority is malformed")]
    MalformedAuthority,
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolFault {
    #[error("capabilities request failed with status {0}")]
    CapabilitiesStatus(u16),
    #[error("capabilities omitted MakeAndModel")]
    MissingMakeAndModel,
    #[error("capabilities omitted MaxWidth")]
    MissingMaxWidth,
    #[error("capabilities omitted MaxHeight")]
    MissingMaxHeight,
    #[error("ScanJobs request failed with status {0}")]
    ScanJobsStatus(u16),
    #[error("ScanJobs response omitted Location")]
    MissingLocation,
    #[error("NextDocument failed with status {0}")]
    NextDocumentStatus(u16),
    #[error("scanner remained busy until the scan deadline")]
    ScannerBusy,
    #[error("endpoint did not resolve")]
    UnresolvedEndpoint,
    #[error("response headers are incomplete")]
    IncompleteHeaders,
    #[error("invalid Content-Length")]
    InvalidContentLength,
    #[error("malformed SANE device line: {0}")]
    MalformedDeviceLine(String),
    #[error("response has no status line")]
    MissingStatusLine,
    #[error("response status line is malformed")]
    InvalidStatusLine,
    #[error("truncated response body: {received} of {expected} bytes")]
    TruncatedBody { received: usize, expected: usize },
    #[error("chunk header is unterminated")]
    UnterminatedChunk,
    #[error("chunk header is not utf-8")]
    NonUtf8Chunk,
    #[error("chunk size is invalid")]
    InvalidChunkSize,
    #[error("chunk body is truncated")]
    TruncatedChunk,
    #[error("scanimage returned no image bytes")]
    EmptyScan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AcquireErrorKind {
    PaddedBitDepth,
    InsufficientBitDepth,
    AmbiguousBitDepth,
    MissingMeasuredDpi,
    BackendUnavailable,
    ScannerTimeout,
    Cancelled,
    OddDuplexPageCount,
    UnsupportedRequest,
    MissingGeometry,
    FlatFieldMismatch,
    SplitCutRejected,
    SplitConflictRejected,
    PairAssociationRejected,
    SameCapturePair,
    UnsupportedFlipModel,
    InvalidPairSide,
    CrossBatchPair,
    PairConfirmationRejected,
    AcquireProtocol,
    ImageDecode,
    TransportIo,
    HelperFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairSideRole {
    Front,
    Back,
}

impl PairSideRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Back => "back",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairConfirmationFault {
    #[error("no geometry exists for this logical item; split and pair the item first")]
    MissingItem,
    #[error(
        "the logical item has no front region; confirm-pair only applies to paired front items"
    )]
    NotFrontItem,
    #[error(
        "geometry is at revision {} but confirmation expects revision {}; re-read the exact current geometry revision",
        .actual.get(),
        .expected.get()
    )]
    StaleGeometryRevision {
        expected: Revision,
        actual: Revision,
    },
    #[error(
        "back status {status:?} is not paired with a front; pair the captures before confirming"
    )]
    NoPairedBack { status: BackStatus },
    #[error(
        "requested back capture {expected} does not match the paired back capture {actual}; confirm the exact paired capture"
    )]
    BackCaptureMismatch {
        expected: RecordId,
        actual: RecordId,
    },
    #[error(
        "back digest does not match the paired capture; re-read the latest geometry and confirm its exact back sha256"
    )]
    BackDigestMismatch,
    #[error("front and back cannot share the capture {capture_id}")]
    SameCapture { capture_id: RecordId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SplitCutFault {
    #[error("cut position {position} is outside 1..{extent}")]
    OutOfRange { position: u32, extent: u32 },
    #[error("cut line has no foreground pixels adjacent across it")]
    NoAdjacentForeground,
    #[error("cut affected {count} components; expected exactly two")]
    AffectedCount { count: usize },
    #[error("cut component was filtered out")]
    ComponentFiltered,
    #[error("cut component is ambiguous")]
    ComponentAmbiguous,
    #[error("cut components do not share a straight axis-aligned common edge")]
    CommonEdge,
    #[error("cut component overlaps another candidate")]
    Overlap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SplitConflictFault {
    #[error(
        "new region conflicts with {count} established front heads; refusing to merge or duplicate them"
    )]
    EstablishedFrontOverlap { count: usize },
    #[error("cut half overlaps an established front region; refusing to duplicate or reassign it")]
    CutHalfOverlapsEstablishedFront,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PairAssociationFault {
    #[error(
        "back cut requires fresh unpaired captures; found {count} existing paired, confirmed, adjusted, or orphan association(s)"
    )]
    ExistingAssociations { count: usize },
    #[error("back cut half is contested or ambiguous between fronts; refusing to guess")]
    AmbiguousCutHalf,
    #[error("back cut halves were not both uniquely paired to distinct plausible fronts")]
    UnpairedCutHalf,
    #[error(
        "ordinary pairing would collapse {count} established back region(s) from a prior cut; repeat with --back-cut"
    )]
    CutBackCollapse { count: usize },
    #[error(
        "ordinary pairing would overwrite {count} confirmed or user-adjusted association(s); refusing to demote them"
    )]
    ProtectedAssociations { count: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
pub enum ErrorKind {
    Acquire(AcquireErrorKind),
    Core(platenpus_core::ErrorKind),
}

#[derive(Debug, thiserror::Error)]
pub enum AcquireError {
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("transport io at {endpoint}: {source}")]
    TransportIo {
        endpoint: String,
        source: std::io::Error,
    },
    #[error("image decode failed: {0}")]
    Decode(#[from] image::ImageError),
    #[error("image has empty dimensions")]
    EmptyImage,
    #[error("image stores samples in a layout Platenpus cannot measure")]
    UnsupportedPixelLayout,
    #[error("padded {effective:?} samples inside a {container:?} container")]
    PaddedBitDepth {
        container: ContainerBitDepth,
        effective: BitDepth,
    },
    #[error("delivered {effective:?} samples cannot satisfy the requested {requested:?}")]
    InsufficientBitDepth {
        requested: BitDepth,
        effective: BitDepth,
    },
    #[error("right-aligned samples cannot establish effective bit depth")]
    AmbiguousBitDepth,
    #[error("image omitted measured DPI metadata")]
    MissingMeasuredDpi,
    #[error("scanner cannot carry {requested:?} samples")]
    UnsupportedBitDepth { requested: BitDepth },
    #[error("scanner does not advertise the {media_source:?} media source")]
    UnsupportedMediaSource { media_source: MediaSource },
    #[error("scanner does not advertise TIFF or PNG for the requested media source")]
    UnsupportedDocumentFormat,
    #[error("duplex scan returned an odd number of pages ({pages})")]
    OddDuplexPageCount { pages: usize },
    #[error("scanner operation cancelled")]
    Cancelled,
    #[error("infrared capture is not verified non-synthetic by this backend")]
    UnsupportedIr,
    #[error("scanner does not advertise {dpi} dpi; supported: {supported:?}")]
    UnsupportedResolution { dpi: u32, supported: Vec<u32> },
    #[error("resolution {dpi} is outside the scanner range")]
    ResolutionOutOfRange { dpi: f64 },
    #[error("scanner does not advertise the {} color mode", .mode.token())]
    UnsupportedColorMode { mode: EsclColorMode },
    #[error("malformed eSCL endpoint {text}: {fault}")]
    MalformedEndpoint { text: String, fault: EndpointFault },
    #[error("device name {value} does not split into manufacturer and model")]
    MissingModel { value: NonBlankText },
    #[error("{transport:?} backend unavailable: {detail}")]
    BackendUnavailable {
        transport: Transport,
        detail: String,
    },
    #[error("scanner protocol error: {fault}")]
    Protocol { fault: ProtocolFault },
    #[error("scanner helper failed: {detail}")]
    HelperFailed { detail: String },
    #[error("scanner operation timed out after {millis} ms")]
    Timeout { millis: u64 },
    #[error("front capture {capture_id} has no geometry; run split first")]
    MissingGeometry { capture_id: RecordId },
    #[error("flat-field reference is {reference:?}; the capture is {capture:?}")]
    FlatFieldMismatch {
        capture: [u32; 2],
        reference: [u32; 2],
    },
    #[error("split cut rejected: {fault}")]
    SplitCutRejected {
        #[from]
        fault: SplitCutFault,
    },
    #[error("split rejected: {fault}")]
    SplitConflictRejected {
        #[from]
        fault: SplitConflictFault,
    },
    #[error("pair rejected: {fault}")]
    PairAssociationRejected {
        #[from]
        fault: PairAssociationFault,
    },
    #[error(
        "front and back capture are the same capture {capture_id}; supply two distinct captures from one flip batch"
    )]
    SameCapturePair { capture_id: RecordId },
    #[error(
        "flip model {flip_model:?} cannot pair captures; use duplex, sheet_horizontal, sheet_vertical, or individual_in_place"
    )]
    UnsupportedFlipModel { flip_model: FlipModel },
    #[error(
        "{} capture {capture_id} has physical side {}; ingest it with a compatible --side or swap --front and --back",
        .role.as_str(),
        .side.as_str()
    )]
    InvalidPairSide {
        role: PairSideRole,
        capture_id: RecordId,
        side: PhysicalSide,
    },
    #[error(
        "front capture {front_capture_id} (batch {front_batch_id}) and back capture {back_capture_id} (batch {back_batch_id}) are not from the same flip batch; scan both sides in one batch"
    )]
    CrossBatchPair {
        front_capture_id: RecordId,
        front_batch_id: BatchId,
        back_capture_id: RecordId,
        back_batch_id: BatchId,
    },
    #[error("pair confirmation rejected: {fault}")]
    PairConfirmationRejected { fault: PairConfirmationFault },
    #[error("archive error: {0}")]
    Core(#[from] platenpus_core::CoreError),
    #[error("contract error: {0}")]
    Contract(#[from] platenpus_contracts::ContractError),
}

impl AcquireError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub fn protocol(fault: ProtocolFault) -> Self {
        Self::Protocol { fault }
    }

    pub fn transport(endpoint: impl Into<String>, source: std::io::Error) -> Self {
        Self::TransportIo {
            endpoint: endpoint.into(),
            source,
        }
    }

    pub fn helper_failed(detail: impl Into<String>) -> Self {
        Self::HelperFailed {
            detail: detail.into(),
        }
    }

    pub const fn kind(&self) -> ErrorKind {
        ErrorKind::Acquire(match self {
            Self::Io { .. } | Self::TransportIo { .. } => AcquireErrorKind::TransportIo,
            Self::Decode(_) => AcquireErrorKind::ImageDecode,
            Self::EmptyImage | Self::UnsupportedPixelLayout => AcquireErrorKind::UnsupportedRequest,
            Self::PaddedBitDepth { .. } => AcquireErrorKind::PaddedBitDepth,
            Self::InsufficientBitDepth { .. } => AcquireErrorKind::InsufficientBitDepth,
            Self::AmbiguousBitDepth => AcquireErrorKind::AmbiguousBitDepth,
            Self::MissingMeasuredDpi => AcquireErrorKind::MissingMeasuredDpi,
            Self::UnsupportedBitDepth { .. }
            | Self::UnsupportedMediaSource { .. }
            | Self::UnsupportedDocumentFormat
            | Self::UnsupportedIr
            | Self::UnsupportedResolution { .. }
            | Self::ResolutionOutOfRange { .. }
            | Self::UnsupportedColorMode { .. }
            | Self::MalformedEndpoint { .. }
            | Self::MissingModel { .. } => AcquireErrorKind::UnsupportedRequest,
            Self::BackendUnavailable { .. } => AcquireErrorKind::BackendUnavailable,
            Self::Protocol { .. } => AcquireErrorKind::AcquireProtocol,
            Self::HelperFailed { .. } => AcquireErrorKind::HelperFailed,
            Self::Timeout { .. } => AcquireErrorKind::ScannerTimeout,
            Self::Cancelled => AcquireErrorKind::Cancelled,
            Self::OddDuplexPageCount { .. } => AcquireErrorKind::OddDuplexPageCount,
            Self::MissingGeometry { .. } => AcquireErrorKind::MissingGeometry,
            Self::FlatFieldMismatch { .. } => AcquireErrorKind::FlatFieldMismatch,
            Self::SplitCutRejected { .. } => AcquireErrorKind::SplitCutRejected,
            Self::SplitConflictRejected { .. } => AcquireErrorKind::SplitConflictRejected,
            Self::PairAssociationRejected { .. } => AcquireErrorKind::PairAssociationRejected,
            Self::SameCapturePair { .. } => AcquireErrorKind::SameCapturePair,
            Self::UnsupportedFlipModel { .. } => AcquireErrorKind::UnsupportedFlipModel,
            Self::InvalidPairSide { .. } => AcquireErrorKind::InvalidPairSide,
            Self::CrossBatchPair { .. } => AcquireErrorKind::CrossBatchPair,
            Self::PairConfirmationRejected { .. } => AcquireErrorKind::PairConfirmationRejected,
            Self::Core(error) => return ErrorKind::Core(error.kind()),
            Self::Contract(_) => return ErrorKind::Core(platenpus_core::ErrorKind::Contract),
        })
    }
}
