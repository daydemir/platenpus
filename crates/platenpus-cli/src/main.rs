#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod enrich;
mod export;

use clap::{ArgGroup, Parser, Subcommand, ValueEnum, value_parser};
use platenpus_acquire::{
    AcquireError, AcquireErrorKind, ArchiveIntent, CancelToken, ConfirmPairRequest,
    ErrorKind as AcquisitionErrorKind, EsclEndpoint, FolderIngestRequest, PairOptions, SaneAdapter,
    ScannerBackend, SplitCut, SplitOptions, WatchOptions, confirm_pair, ingest_folder,
    inspect_file, pair_captures, preview_split_capture, split_capture, watch_folder,
};
use platenpus_color::{
    ColorError, ColorErrorKind, FilmPhysicsInput, IrOptions, RenderRequest, render_item,
};
use platenpus_contracts::{
    BatchId, BitDepth, BoundsPx, Finite, FlipModel, LogicalItemId, Matrix3x3, MediaSource,
    NonBlankText, NonNegativeFinite, OpenUnitInterval, PhysicalSide, Polarity, PositiveFinite,
    ProducerVersion, RecordId, RequestedSettings, Revision, Sha256Digest, StockMedium,
    TransferFunction, UnitInterval, WorkingSpace, relative_optical_density,
};
use platenpus_core::{
    Attachment, CoreError, ErrorDetail, IngestRequest, LedgerRecord, SidecarDir, append, entries,
    ingest_file, init, repair_manifest, status, verify,
};
use platenpus_enrich::{EnrichError, EnrichErrorKind};
use platenpus_export::{ExportError, ExportErrorKind};
use serde::Serialize;
use std::io::Write;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const PRODUCER_VERSION: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
enum ErrorKind {
    Core(platenpus_core::ErrorKind),
    Acquire(AcquireErrorKind),
    Color(ColorErrorKind),
    Enrich(EnrichErrorKind),
    Export(ExportErrorKind),
    Cli(CliErrorKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CliErrorKind {
    InvalidArguments,
    VerificationFailed,
}

#[derive(Parser)]
#[command(
    name = "platenpus",
    version,
    about = "CLI-first photo and film scanning studio"
)]
struct Cli {
    #[arg(
        long,
        visible_alias = "archive",
        global = true,
        default_value = ".",
        value_name = "DIR"
    )]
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
    #[command(about = "Watch for stable images until cancelled or the pass limit is reached")]
    WatchFolder {
        #[arg(long, value_name = "DIR")]
        folder: PathBuf,
        #[arg(long, value_parser = value_parser!(BatchId))]
        batch_id: BatchId,
        #[arg(long, value_enum)]
        side: PhysicalSide,
        #[arg(long, default_value = "500")]
        poll_interval_ms: NonZeroU64,
        #[arg(long, default_value_t = 40)]
        stability_window_ms: u64,
        #[arg(long)]
        max_passes: Option<NonZeroUsize>,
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
        #[arg(
            long,
            value_name = "FILE",
            default_value = "scanimage",
            conflicts_with = "escl"
        )]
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
        #[arg(long)]
        request_ir: bool,
        #[arg(long, default_value = "120")]
        timeout_secs: NonZeroU64,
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
        #[arg(
            long,
            value_name = "x:NN|y:NN",
            value_parser = split_cut,
            help = "Split one touching foreground along an explicit pixel edge before the column/row (lowercase x/y and unsigned ASCII digits)"
        )]
        cut: Option<SplitCut>,
        #[arg(long, help = "Preview split regions only without committing records")]
        dry_run: bool,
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
        #[arg(
            long,
            value_name = "x:NN|y:NN",
            value_parser = split_cut,
            help = "Split one touching back foreground along an explicit pixel edge in the scanned back sheet before the column/row (lowercase x/y and unsigned ASCII digits)"
        )]
        back_cut: Option<SplitCut>,
    },
    #[command(
        about = "Confirm a paired back on the exact geometry revision before rendering and exporting"
    )]
    ConfirmPair {
        #[arg(long, value_parser = value_parser!(LogicalItemId))]
        item_id: LogicalItemId,
        #[arg(long, value_parser = value_parser!(Revision))]
        geometry_revision: Revision,
        #[arg(long, value_parser = value_parser!(RecordId))]
        back_capture_id: RecordId,
        #[arg(long, value_parser = value_parser!(Sha256Digest))]
        back_sha256: Sha256Digest,
    },
    #[command(about = "Restore one item and seal a render revision")]
    Render {
        #[arg(long, value_parser = value_parser!(LogicalItemId))]
        item_id: LogicalItemId,
        #[arg(long, value_enum, default_value = "linear_srgb")]
        working_space: WorkingSpace,
        #[arg(long, value_enum)]
        stock: StockMedium,
        #[arg(long, value_enum)]
        polarity: Polarity,
        #[arg(
            long,
            value_enum,
            help = "Declare the transfer function of an unmeasured file ingest"
        )]
        input_transfer: Option<DeclaredTransfer>,
        #[arg(long, value_parser = value_parser!(Finite), allow_negative_numbers = true)]
        hd_toe: Option<Finite>,
        #[arg(long, value_parser = value_parser!(Finite), allow_negative_numbers = true)]
        hd_shoulder: Option<Finite>,
        #[arg(long, value_name = "M00,M01,M02,M10,M11,M12,M20,M21,M22", value_parser = crosstalk_matrix, allow_hyphen_values = true)]
        crosstalk_3x3: Option<Matrix3x3>,
        #[arg(long, value_name = "R,G,B", value_parser = csv_array::<OpenUnitInterval, 3>, help = "Linear film base, otherwise estimated from the brightest percent of the item")]
        film_base_rgb: Option<[OpenUnitInterval; 3]>,
        #[arg(long, value_name = "R,G,B", value_parser = csv_array::<UnitInterval, 3>)]
        fade_survival_rgb: Option<[UnitInterval; 3]>,
        #[arg(long)]
        enable_ir: bool,
        #[arg(long = "protect-region", value_name = "X0,Y0,X1,Y1", value_parser = protected_region)]
        protected_regions: Vec<BoundsPx>,
        #[arg(long, value_name = "PATH")]
        master_out: Option<PathBuf>,
    },
    #[command(about = "Enrich archive metadata offline", subcommand)]
    Enrich(enrich::EnrichCommand),
    #[command(about = "Export rendered items and inspect receipts", subcommand)]
    Export(export::ExportCommand),
}

fn csv_array<T: std::str::FromStr, const N: usize>(text: &str) -> Result<[T; N], String>
where
    T::Err: std::fmt::Display,
{
    text.split(',')
        .map(|value| value.parse::<T>().map_err(|error| error.to_string()))
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| format!("expected {N} comma-separated values"))
}

fn protected_region(text: &str) -> Result<BoundsPx, String> {
    BoundsPx::new(csv_array::<u32, 4>(text)?).map_err(|error| error.to_string())
}

fn master_destination(root: &Path, path: &Path) -> Result<PathBuf, CliError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .map_err(|error| CoreError::io(parent, error))?;
    let archive = root.join("archive");
    let archive = archive
        .canonicalize()
        .map_err(|error| CoreError::io(archive, error))?;
    if parent.starts_with(archive) {
        return Err(CliError::InvalidArguments(
            "master output must be outside the managed archive".to_owned(),
        ));
    }
    let name = path
        .file_name()
        .ok_or_else(|| CliError::InvalidArguments("master output must name a file".to_owned()))?;
    let destination = parent.join(name);
    match destination.symlink_metadata() {
        Ok(_) => Err(CliError::InvalidArguments(format!(
            "master output already exists: {}",
            destination.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(destination),
        Err(error) => Err(CoreError::io(destination, error).into()),
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum DeclaredTransfer {
    Linear,
    Srgb,
    Gamma22,
}

impl From<DeclaredTransfer> for TransferFunction {
    fn from(value: DeclaredTransfer) -> Self {
        match value {
            DeclaredTransfer::Linear => Self::Linear,
            DeclaredTransfer::Srgb => Self::Srgb,
            DeclaredTransfer::Gamma22 => Self::Gamma22,
        }
    }
}

fn crosstalk_matrix(text: &str) -> Result<Matrix3x3, String> {
    Matrix3x3::new(csv_array::<f64, 9>(text)?).map_err(|error| error.to_string())
}

fn split_cut(text: &str) -> Result<SplitCut, String> {
    let (axis, digits) = text
        .split_once(':')
        .ok_or_else(|| format!("cut must be x:NN or y:NN, found {text}"))?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "cut position must consist of unsigned ASCII decimal digits: {text}"
        ));
    }
    let position = digits
        .parse::<u32>()
        .map_err(|_| format!("cut position overflows a 32-bit unsigned integer: {text}"))?;
    match axis {
        "x" => Ok(SplitCut::Vertical(position)),
        "y" => Ok(SplitCut::Horizontal(position)),
        _ => Err(format!("cut axis must be lowercase x or y: {text}")),
    }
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
    #[error(transparent)]
    Color(#[from] ColorError),
    #[error(transparent)]
    Enrich(#[from] EnrichError),
    #[error(transparent)]
    Export(#[from] ExportError),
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
            Self::Core(error)
            | Self::Color(ColorError::Core(error))
            | Self::Enrich(EnrichError::Core(error))
            | Self::Export(ExportError::Core(error)) => ErrorOutput {
                error_kind: ErrorKind::Core(error.kind()),
                message: error.to_string(),
                detail: error.detail(),
            },
            Self::Acquire(AcquireError::Core(error)) => ErrorOutput {
                error_kind: ErrorKind::Core(error.kind()),
                message: error.to_string(),
                detail: error.detail(),
            },
            Self::Acquire(AcquireError::Contract(error))
            | Self::Color(ColorError::Contract(error))
            | Self::Enrich(EnrichError::Contract(error))
            | Self::Export(ExportError::Contract(error)) => ErrorOutput {
                error_kind: ErrorKind::Core(platenpus_core::ErrorKind::Contract),
                message: error.to_string(),
                detail: Some(ErrorDetail::Contract(error)),
            },
            Self::Acquire(error) => {
                let kind = match error.kind() {
                    AcquisitionErrorKind::Acquire(kind) => ErrorKind::Acquire(kind),
                    AcquisitionErrorKind::Core(kind) => ErrorKind::Core(kind),
                };
                ErrorOutput::new(kind, error.to_string())
            }
            Self::Color(error) => {
                ErrorOutput::new(ErrorKind::Color(error.kind()), error.to_string())
            }
            Self::Enrich(error) => {
                ErrorOutput::new(ErrorKind::Enrich(error.kind()), error.to_string())
            }
            Self::Export(error) => {
                ErrorOutput::new(ErrorKind::Export(error.kind()), error.to_string())
            }
            Self::VerificationFailed(_) => ErrorOutput::new(
                ErrorKind::Cli(CliErrorKind::VerificationFailed),
                self.to_string(),
            ),
            Self::InvalidArguments(_) => ErrorOutput::new(
                ErrorKind::Cli(CliErrorKind::InvalidArguments),
                self.to_string(),
            ),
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

fn sane_backend(
    binary: PathBuf,
    device_id: &str,
    timeout: Duration,
    settings: &RequestedSettings,
) -> Result<ScannerBackend, CliError> {
    let adapter = SaneAdapter::new(binary).with_timeout(timeout);
    let device = adapter.find_device(device_id, settings)?.ok_or_else(|| {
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
        Command::WatchFolder {
            folder,
            batch_id,
            side,
            poll_interval_ms,
            stability_window_ms,
            max_passes,
        } => {
            watch_folder(
                root,
                &FolderIngestRequest {
                    folder,
                    batch_id,
                    side,
                    producer_version: producer_version()?,
                },
                &WatchOptions {
                    stability_window: Duration::from_millis(stability_window_ms),
                },
                Duration::from_millis(poll_interval_ms.get()),
                max_passes,
                &CancelToken::default(),
            )?;
            emit(&status(root)?)
        }
        Command::Enrich(command) => command.run(root),
        Command::Export(command) => command.run(root),
        Command::Render {
            item_id,
            working_space,
            stock,
            polarity,
            input_transfer,
            hd_toe,
            hd_shoulder,
            crosstalk_3x3,
            film_base_rgb,
            fade_survival_rgb,
            enable_ir,
            protected_regions,
            master_out,
        } => {
            let master_out = master_out
                .as_deref()
                .map(|path| master_destination(root, path))
                .transpose()?;
            let film_physics =
                FilmPhysicsInput::from_parameters(polarity, stock, film_base_rgb, crosstalk_3x3)?;
            let operations = film_physics.render_operations_with_curve(
                fade_survival_rgb,
                hd_toe,
                hd_shoulder,
            )?;
            let report = render_item(
                root,
                RenderRequest {
                    logical_item_id: item_id,
                    working_space,
                    input_transfer: input_transfer.map(Into::into),
                    film_physics,
                    operations,
                    user_protected_regions_px: protected_regions,
                    ir_options: enable_ir.then(IrOptions::default),
                },
            )?;
            if let Some(path) = master_out {
                let mut file = std::fs::File::create_new(&path)
                    .map_err(|error| CoreError::io(&path, error))?;
                file.write_all(&report.master_rgb_tiff)
                    .map_err(|error| CoreError::io(&path, error))?;
            }
            emit(&report)
        }
        Command::Acquire {
            escl,
            sane_device,
            sane_binary,
            batch_id,
            side,
            dpi,
            bit_depth,
            media_source,
            request_ir,
            timeout_secs,
        } => {
            let timeout = Duration::from_secs(timeout_secs.get());
            let settings = RequestedSettings {
                dpi,
                bit_depth_per_channel: bit_depth,
                media_source,
                request_ir,
                exposure_ev: None,
            };
            let backend = if let Some(device) = sane_device {
                sane_backend(sane_binary, device.as_str(), timeout, &settings)?
            } else {
                ScannerBackend::Escl(escl.ok_or_else(|| {
                    CliError::InvalidArguments("select --escl or --sane-device".to_owned())
                })?)
            };
            let scans = backend.scan(&settings, timeout, &CancelToken::default())?;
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
            cut,
            dry_run,
        } => {
            let options = SplitOptions {
                foreground_threshold,
                min_component_area_px,
                min_fill_ratio,
                min_border_contrast,
                cut,
            };
            let producer = producer_version()?;
            let report = match dry_run {
                true => preview_split_capture(
                    root,
                    &capture_id,
                    flat_field.as_deref(),
                    &options,
                    &producer,
                )?,
                false => split_capture(
                    root,
                    &capture_id,
                    flat_field.as_deref(),
                    &options,
                    &producer,
                )?,
            };
            emit(&report)
        }
        Command::Pair {
            front,
            back,
            flip_model,
            max_match_cost,
            ambiguity_margin,
            back_cut,
        } => emit(&pair_captures(
            root,
            &front,
            &back,
            &PairOptions {
                flip_model,
                max_match_cost,
                ambiguity_margin,
                split: SplitOptions {
                    cut: back_cut,
                    ..SplitOptions::DEFAULT
                },
                ..PairOptions::DEFAULT
            },
            &producer_version()?,
        )?),
        Command::ConfirmPair {
            item_id,
            geometry_revision,
            back_capture_id,
            back_sha256,
        } => emit(&confirm_pair(
            root,
            &ConfirmPairRequest {
                logical_item_id: item_id,
                expected_geometry_revision: geometry_revision,
                back_capture_id,
                back_sha256,
                producer_version: producer_version()?,
            },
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
