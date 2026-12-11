#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use clap::{ArgGroup, Parser, Subcommand, value_parser};
use platenpus_acquire::{
    AcquireError, AcquireErrorKind, ArchiveIntent, EsclEndpoint, FolderIngestRequest, PairOptions,
    SaneAdapter, ScannerBackend, SplitOptions, WatchOptions, ingest_folder, inspect_file,
    pair_captures, split_capture,
};
use platenpus_contracts::{
    BatchId, BitDepth, FlipModel, MediaSource, NonBlankText, NonNegativeFinite, OpenUnitInterval,
    PhysicalSide, PositiveFinite, ProducerVersion, RecordId, RequestedSettings, Sha256Digest,
    UnitInterval, relative_optical_density,
};
use platenpus_core::{
    Attachment, CoreError, ErrorDetail, IngestRequest, LedgerRecord, SidecarDir, append, entries,
    ingest_file, init, repair_manifest, status, verify,
};
use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;

const PRODUCER_VERSION: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ErrorKind {
    InvalidArguments,
    VerificationFailed,
    NotInitialized,
    AlreadyInitialized,
    DirtyArchive,
    LockMissing,
    Archive,
    Invariant,
    Asset,
    UnknownContract,
    NonUtf8Path,
    OffsetOutOfRange,
    Contract,
    Json,
    Io,
    CaptureNotFound,
    PaddedBitDepth,
    InsufficientBitDepth,
    AmbiguousBitDepth,
    MissingMeasuredDpi,
    MissingGeometry,
    FlatFieldMismatch,
    BackendUnavailable,
    ScannerTimeout,
    UnsupportedRequest,
    AcquireProtocol,
    ImageDecode,
    TransportIo,
    HelperFailed,
}

impl From<platenpus_core::ErrorKind> for ErrorKind {
    fn from(kind: platenpus_core::ErrorKind) -> Self {
        match kind {
            platenpus_core::ErrorKind::NotInitialized => Self::NotInitialized,
            platenpus_core::ErrorKind::AlreadyInitialized => Self::AlreadyInitialized,
            platenpus_core::ErrorKind::DirtyArchive => Self::DirtyArchive,
            platenpus_core::ErrorKind::LockMissing => Self::LockMissing,
            platenpus_core::ErrorKind::Archive => Self::Archive,
            platenpus_core::ErrorKind::Invariant => Self::Invariant,
            platenpus_core::ErrorKind::Asset => Self::Asset,
            platenpus_core::ErrorKind::UnknownContract => Self::UnknownContract,
            platenpus_core::ErrorKind::NonUtf8Path => Self::NonUtf8Path,
            platenpus_core::ErrorKind::OffsetOutOfRange => Self::OffsetOutOfRange,
            platenpus_core::ErrorKind::CaptureNotFound => Self::CaptureNotFound,
            platenpus_core::ErrorKind::Contract => Self::Contract,
            platenpus_core::ErrorKind::Json => Self::Json,
            platenpus_core::ErrorKind::Io => Self::Io,
        }
    }
}

impl From<AcquireErrorKind> for ErrorKind {
    fn from(kind: AcquireErrorKind) -> Self {
        match kind {
            AcquireErrorKind::PaddedBitDepth => Self::PaddedBitDepth,
            AcquireErrorKind::InsufficientBitDepth => Self::InsufficientBitDepth,
            AcquireErrorKind::MissingMeasuredDpi => Self::MissingMeasuredDpi,
            AcquireErrorKind::BackendUnavailable => Self::BackendUnavailable,
            AcquireErrorKind::ScannerTimeout => Self::ScannerTimeout,
            AcquireErrorKind::UnsupportedRequest => Self::UnsupportedRequest,
            AcquireErrorKind::MissingGeometry => Self::MissingGeometry,
            AcquireErrorKind::FlatFieldMismatch => Self::FlatFieldMismatch,
            AcquireErrorKind::AcquireProtocol => Self::AcquireProtocol,
            AcquireErrorKind::ImageDecode => Self::ImageDecode,
            AcquireErrorKind::TransportIo => Self::TransportIo,
            AcquireErrorKind::HelperFailed => Self::HelperFailed,
            AcquireErrorKind::Io => Self::Io,
            AcquireErrorKind::Archive(kind) => Self::from(kind),
            AcquireErrorKind::AmbiguousBitDepth => Self::AmbiguousBitDepth,
            AcquireErrorKind::Contract => Self::Contract,
        }
    }
}

#[derive(Parser)]
#[command(
    name = "platenpus",
    version,
    about = "CLI-first photo and film scanning studio"
)]
struct Cli {
    #[arg(long, global = true, default_value = ".", value_name = "DIR")]
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Initialize an empty immutable archive at --root")]
    Init,
    #[command(about = "Ingest one file into the archive under a content address")]
    Ingest {
        #[arg(long, value_name = "FILE")]
        source: PathBuf,
        #[arg(long, value_name = "FILE")]
        icc_profile: Option<PathBuf>,
        #[arg(long, value_name = "FILE")]
        ir_plane: Option<PathBuf>,
        #[arg(long, value_parser = value_parser!(RecordId))]
        capture_id: RecordId,
        #[arg(long, value_parser = value_parser!(BatchId))]
        batch_id: BatchId,
        #[arg(long, value_name = "SIDE", value_enum)]
        side: PhysicalSide,
    },
    #[command(about = "Verify ledger hash chain, manifest and every asset")]
    Verify {
        #[arg(long, value_name = "SHA256")]
        anchor: Option<Sha256Digest>,
    },
    #[command(about = "Seal one contract record from a JSON file into the ledger")]
    Append {
        #[arg(long, value_name = "FILE")]
        record: PathBuf,
        #[arg(
            long = "attach",
            value_name = "SIDECAR=FILE",
            value_parser = attachment,
            help = "Stage a sidecar and its record atomically (preview|export_spool)=FILE"
        )]
        attach: Vec<Attachment>,
    },
    #[command(about = "Summarize captures, items, assertions and receipts")]
    Status,
    #[command(about = "Print every verified ledger entry")]
    Log,
    #[command(
        about = "Recover a torn ledger tail, rebuild manifest.json and quarantine unreferenced archive files"
    )]
    RepairManifest {
        #[arg(long, value_name = "SHA256")]
        anchor: Option<Sha256Digest>,
    },
    #[command(about = "Compute relative optical density -log10(max(T, eps) / T_b)")]
    Density {
        #[arg(long, allow_hyphen_values = true)]
        transmittance: f64,
        #[arg(long, allow_hyphen_values = true)]
        base_transmittance: f64,
        #[arg(long, default_value_t = 1e-6, allow_hyphen_values = true)]
        epsilon: f64,
    },
    #[command(about = "Report dimensions, container depth and measured effective depth")]
    InspectImage {
        #[arg(long, value_name = "FILE")]
        source: PathBuf,
    },
    #[command(about = "Ingest every stable image in a folder, skipping archived bytes")]
    IngestFolder {
        #[arg(long, value_name = "DIR")]
        folder: PathBuf,
        #[arg(long, value_parser = value_parser!(BatchId))]
        batch_id: BatchId,
        #[arg(long, value_name = "SIDE", value_enum)]
        side: PhysicalSide,
    },
    #[command(
        about = "Scan through eSCL or SANE and seal the capture",
        group = ArgGroup::new("backend")
            .required(true)
            .multiple(false)
            .args(["escl", "sane_device"])
    )]
    Acquire {
        #[arg(long, value_name = "URL")]
        escl: Option<EsclEndpoint>,
        #[arg(long, value_name = "DEVICE")]
        sane_device: Option<NonBlankText>,
        #[arg(long, value_name = "FILE", default_value = "scanimage")]
        sane_binary: PathBuf,
        #[arg(long, value_parser = value_parser!(BatchId))]
        batch_id: BatchId,
        #[arg(long, value_name = "SIDE", value_enum)]
        side: PhysicalSide,
        #[arg(long, value_parser = value_parser!(PositiveFinite))]
        dpi: PositiveFinite,
        #[arg(long, value_name = "BITS", value_enum)]
        bit_depth: BitDepth,
        #[arg(long, value_name = "SOURCE", value_enum, default_value = "platen")]
        media_source: MediaSource,
    },
    #[command(about = "Split a flatbed capture into item geometry records")]
    Split {
        #[arg(long, value_parser = value_parser!(RecordId))]
        capture_id: RecordId,
        #[arg(long, value_name = "FILE")]
        flat_field: Option<PathBuf>,
        #[arg(
            long,
            value_parser = value_parser!(NonNegativeFinite),
            default_value_t = SplitOptions::DEFAULT.foreground_threshold
        )]
        foreground_threshold: NonNegativeFinite,
        #[arg(long, default_value_t = SplitOptions::DEFAULT.min_component_area_px)]
        min_component_area_px: u32,
        #[arg(long, value_parser = value_parser!(UnitInterval), default_value_t = SplitOptions::DEFAULT.min_fill_ratio)]
        min_fill_ratio: UnitInterval,
        #[arg(
            long,
            value_parser = value_parser!(NonNegativeFinite),
            default_value_t = SplitOptions::DEFAULT.min_border_contrast
        )]
        min_border_contrast: NonNegativeFinite,
    },
    #[command(about = "Pair front geometry with a captured flip batch")]
    Pair {
        #[arg(long, value_parser = value_parser!(RecordId))]
        front: RecordId,
        #[arg(long, value_parser = value_parser!(RecordId))]
        back: RecordId,
        #[arg(long, value_name = "MODEL", value_enum, default_value = "duplex")]
        flip_model: FlipModel,
        #[arg(
            long,
            value_parser = value_parser!(NonNegativeFinite),
            default_value_t = PairOptions::DEFAULT.max_match_cost
        )]
        max_match_cost: NonNegativeFinite,
        #[arg(
            long,
            value_parser = value_parser!(NonNegativeFinite),
            default_value_t = PairOptions::DEFAULT.ambiguity_margin
        )]
        ambiguity_margin: NonNegativeFinite,
    },
}

fn attachment(text: &str) -> Result<Attachment, String> {
    let (name, path) = text
        .split_once('=')
        .ok_or_else(|| format!("expected <sidecar_dir>=<FILE>, found {text}"))?;
    let dir = SidecarDir::from_name(name).ok_or_else(|| {
        let expected = SidecarDir::ALL
            .iter()
            .map(|dir| dir.name())
            .collect::<Vec<_>>()
            .join(", ");
        format!("unknown sidecar directory {name}; expected one of {expected}")
    })?;
    match path.is_empty() {
        true => Err(format!("missing file path in {text}")),
        false => Ok(Attachment::new(dir, path)),
    }
}

#[derive(Serialize)]
struct DensityOutput {
    transmittance: f64,
    base_transmittance: f64,
    epsilon: f64,
    relative_optical_density: f64,
}

#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error(transparent)]
    Acquire(#[from] AcquireError),
    #[error("verification failed with {0} issue(s)")]
    VerificationFailed(usize),
    #[error("{0}")]
    InvalidArguments(String),
}

#[derive(Serialize)]
struct ErrorOutput<'a> {
    error_kind: ErrorKind,
    message: String,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    detail: Option<ErrorDetail<'a>>,
}

impl ErrorOutput<'_> {
    fn new(kind: ErrorKind, message: String) -> Self {
        Self {
            error_kind: kind,
            message,
            detail: None,
        }
    }

    fn report(&self) -> ExitCode {
        let _ = serde_json::to_writer(std::io::stderr(), self);
        let _ = std::io::Write::write_all(&mut std::io::stderr(), b"\n");
        ExitCode::FAILURE
    }
}

impl CliError {
    fn output(&self) -> ErrorOutput<'_> {
        match self {
            Self::Core(error) => ErrorOutput {
                error_kind: ErrorKind::from(error.kind()),
                message: error.to_string(),
                detail: error.detail(),
            },
            Self::Acquire(acquire @ AcquireError::Core(error)) => ErrorOutput {
                error_kind: ErrorKind::from(acquire.kind()),
                message: error.to_string(),
                detail: error.detail(),
            },
            Self::Acquire(error) => {
                ErrorOutput::new(ErrorKind::from(error.kind()), error.to_string())
            }
            Self::VerificationFailed(_) => {
                ErrorOutput::new(ErrorKind::VerificationFailed, self.to_string())
            }
            Self::InvalidArguments(_) => {
                ErrorOutput::new(ErrorKind::InvalidArguments, self.to_string())
            }
        }
    }
}

fn emit<T: Serialize>(value: &T) -> Result<(), CliError> {
    let text = serde_json::to_string_pretty(value).map_err(CoreError::Json)?;
    println!("{text}");
    Ok(())
}

fn producer_version() -> Result<ProducerVersion, CliError> {
    Ok(ProducerVersion::new(PRODUCER_VERSION).map_err(CoreError::from)?)
}

fn sane_backend(binary: PathBuf, device_id: &str) -> Result<ScannerBackend, CliError> {
    let adapter = SaneAdapter::new(binary);
    let device = adapter
        .list_devices()?
        .into_iter()
        .find(|device| device.id.as_str() == device_id)
        .ok_or_else(|| {
            CliError::InvalidArguments(format!("SANE device {device_id} is not available"))
        })?;
    Ok(ScannerBackend::Sane { adapter, device })
}

fn run(cli: Cli) -> Result<(), CliError> {
    let root = cli.root.as_path();
    match cli.command {
        Command::Init => emit(&init(root)?),
        Command::Status => emit(&status(root)?),
        Command::Log => emit(&entries(root)?),
        Command::RepairManifest { anchor } => emit(&repair_manifest(root, anchor)?),
        Command::Verify { anchor } => {
            let report = verify(root, anchor)?;
            emit(&report)?;
            match report.ok {
                true => Ok(()),
                false => Err(CliError::VerificationFailed(
                    report.issues.len() + report.archive_issues.len(),
                )),
            }
        }
        Command::Ingest {
            source,
            icc_profile,
            ir_plane,
            capture_id,
            batch_id,
            side,
        } => emit(&ingest_file(
            root,
            IngestRequest {
                source_path: source,
                icc_profile,
                ir_plane,
                capture_id,
                batch_id,
                side,
                producer_version: producer_version()?,
            },
        )?),
        Command::Append { record, attach } => {
            let text =
                std::fs::read_to_string(&record).map_err(|error| CoreError::io(&record, error))?;
            emit(&append(root, LedgerRecord::from_json(&text)?, &attach)?)
        }
        Command::Density {
            transmittance,
            base_transmittance,
            epsilon,
        } => {
            let transmittance = UnitInterval::new(transmittance).map_err(CoreError::from)?;
            let base_transmittance =
                OpenUnitInterval::new(base_transmittance).map_err(CoreError::from)?;
            let epsilon = OpenUnitInterval::new(epsilon).map_err(CoreError::from)?;
            emit(&DensityOutput {
                transmittance: transmittance.get(),
                base_transmittance: base_transmittance.get(),
                epsilon: epsilon.get(),
                relative_optical_density: relative_optical_density(
                    transmittance,
                    base_transmittance,
                    epsilon,
                ),
            })
        }
        Command::InspectImage { source } => emit(&inspect_file(&source)?),
        Command::IngestFolder {
            folder,
            batch_id,
            side,
        } => emit(&ingest_folder(
            root,
            &FolderIngestRequest {
                folder,
                batch_id,
                side,
                producer_version: producer_version()?,
            },
            &WatchOptions::default(),
        )?),
        Command::Acquire {
            escl,
            sane_device,
            sane_binary,
            batch_id,
            side,
            dpi,
            bit_depth,
            media_source,
        } => {
            let settings = RequestedSettings {
                dpi,
                bit_depth_per_channel: bit_depth,
                media_source,
                request_ir: false,
                exposure_ev: None,
            };
            let backend = escl
                .map(ScannerBackend::Escl)
                .map(Ok)
                .or_else(|| sane_device.map(|device| sane_backend(sane_binary, device.as_str())))
                .ok_or_else(|| {
                    CliError::InvalidArguments("select --escl or --sane-device".to_owned())
                })??;
            let scans = backend.scan(&settings)?;
            emit(&platenpus_acquire::acquire_and_archive(
                root,
                scans,
                ArchiveIntent {
                    batch_id,
                    side,
                    producer_version: producer_version()?,
                },
            )?)
        }
        Command::Split {
            capture_id,
            flat_field,
            foreground_threshold,
            min_component_area_px,
            min_fill_ratio,
            min_border_contrast,
        } => emit(&split_capture(
            root,
            &capture_id,
            flat_field.as_deref(),
            &SplitOptions {
                foreground_threshold,
                min_component_area_px,
                min_fill_ratio,
                min_border_contrast,
            },
            &producer_version()?,
        )?),
        Command::Pair {
            front,
            back,
            flip_model,
            max_match_cost,
            ambiguity_margin,
        } => emit(&pair_captures(
            root,
            &front,
            &back,
            &PairOptions {
                flip_model,
                max_match_cost,
                ambiguity_margin,
                ..PairOptions::DEFAULT
            },
            &producer_version()?,
        )?),
    }
}

fn main() -> ExitCode {
    match Cli::try_parse() {
        Ok(cli) => match run(cli) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => error.output().report(),
        },
        Err(error) if !error.use_stderr() => {
            let _ = error.print();
            ExitCode::SUCCESS
        }
        Err(error) => CliError::InvalidArguments(error.to_string())
            .output()
            .report(),
    }
}
