#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use clap::{Parser, Subcommand, value_parser};
use platenpus_contracts::{
    BatchId, OpenUnitInterval, PhysicalSide, ProducerVersion, RecordId, Sha256Digest, UnitInterval,
    relative_optical_density,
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
            platenpus_core::ErrorKind::Contract => Self::Contract,
            platenpus_core::ErrorKind::Json => Self::Json,
            platenpus_core::ErrorKind::Io => Self::Io,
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
                producer_version: ProducerVersion::new(PRODUCER_VERSION)
                    .map_err(CoreError::from)?,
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
