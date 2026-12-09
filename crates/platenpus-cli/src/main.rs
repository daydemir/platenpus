#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use clap::{Parser, Subcommand, value_parser};
use platenpus_contracts::{
    BatchId, PhysicalSide, ProducerVersion, RecordId, Sha256Digest, UtcTimestamp,
    relative_optical_density,
};
use platenpus_core::{
    ArchiveIssue, Attachment, CoreError, ErrorKind, IngestRequest, LedgerRecord, SidecarDir,
    append, ingest_file, init, repair_manifest, status, verify,
};
use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;

const PRODUCER_VERSION: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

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
        #[arg(long, value_name = "RFC3339")]
        captured_at: UtcTimestamp,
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
            value_name = "DIR=FILE",
            value_parser = AttachmentArg::parse,
            help = "Stage a sidecar and its record atomically (profiles|preview|export_spool)=FILE"
        )]
        attach: Vec<AttachmentArg>,
    },
    #[command(about = "Summarize captures, items, assertions and receipts")]
    Status,
    #[command(
        about = "Recover a torn ledger tail, rebuild manifest.json and quarantine unreferenced archive files"
    )]
    RepairManifest {
        #[arg(long, value_name = "SHA256")]
        anchor: Option<Sha256Digest>,
    },
    #[command(about = "Compute relative optical density -log10(max(T, eps) / T_b)")]
    Density {
        #[arg(long)]
        transmittance: f64,
        #[arg(long)]
        base_transmittance: f64,
        #[arg(long, default_value_t = 1e-6)]
        epsilon: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AttachmentArg {
    dir: SidecarDir,
    path: PathBuf,
}

impl AttachmentArg {
    fn parse(text: &str) -> Result<Self, String> {
        let (dir, path) = text
            .split_once('=')
            .ok_or_else(|| format!("expected <sidecar_dir>=<FILE>, found {text}"))?;
        let dir = SidecarDir::from_name(dir).ok_or_else(|| {
            format!(
                "unknown sidecar directory {dir}; expected one of profiles, preview, export_spool"
            )
        })?;
        let path = PathBuf::from(path);
        if path.as_os_str().is_empty() {
            return Err(format!("missing file path in {text}"));
        }
        Ok(Self { dir, path })
    }

    fn into_attachment(self) -> Attachment {
        Attachment::new(self.dir, self.path)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
enum ErrorKindOutput {
    Cli(CliErrorKind),
    Core(ErrorKind),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ErrorDetail<'a> {
    Issue(&'a platenpus_core::IssueKind),
    ArchiveIssue(&'a ArchiveIssue),
}

#[derive(Serialize)]
struct ErrorOutput<'a> {
    error_kind: ErrorKindOutput,
    message: String,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    detail: Option<ErrorDetail<'a>>,
}

impl ErrorOutput<'_> {
    fn new(kind: ErrorKindOutput, message: String) -> Self {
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
                error_kind: ErrorKindOutput::Core(error.kind()),
                message: error.to_string(),
                detail: error
                    .issue()
                    .map(ErrorDetail::Issue)
                    .or_else(|| error.archive_issue().map(ErrorDetail::ArchiveIssue)),
            },
            Self::VerificationFailed(_) => ErrorOutput::new(
                ErrorKindOutput::Cli(CliErrorKind::VerificationFailed),
                self.to_string(),
            ),
            Self::InvalidArguments(_) => ErrorOutput::new(
                ErrorKindOutput::Cli(CliErrorKind::InvalidArguments),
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

fn run(cli: Cli) -> Result<(), CliError> {
    let root = cli.root.as_path();
    match cli.command {
        Command::Init => emit(&init(root)?),
        Command::Status => emit(&status(root)?),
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
            captured_at,
        } => emit(&ingest_file(
            root,
            IngestRequest {
                source_path: source,
                icc_profile,
                ir_plane,
                capture_id,
                batch_id,
                side,
                captured_at_utc: captured_at,
                producer_version: ProducerVersion::new(PRODUCER_VERSION)
                    .map_err(CoreError::from)?,
            },
        )?),
        Command::Append { record, attach } => {
            let text =
                std::fs::read_to_string(&record).map_err(|error| CoreError::io(&record, error))?;
            let attachments: Vec<Attachment> = attach
                .into_iter()
                .map(AttachmentArg::into_attachment)
                .collect();
            emit(&append(
                root,
                LedgerRecord::from_json(&text)?,
                &attachments,
            )?)
        }
        Command::Density {
            transmittance,
            base_transmittance,
            epsilon,
        } => emit(&DensityOutput {
            transmittance,
            base_transmittance,
            epsilon,
            relative_optical_density: relative_optical_density(
                transmittance,
                base_transmittance,
                epsilon,
            )
            .map_err(CoreError::from)?,
        }),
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
