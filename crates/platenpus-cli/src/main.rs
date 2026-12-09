#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use clap::{Parser, Subcommand, value_parser};
use platenpus_contracts::{
    BatchId, PhysicalSide, ProducerVersion, RecordId, Sha256Digest, UtcTimestamp,
    relative_optical_density,
};
use platenpus_core::{
    AppendReceipt, ArchiveIssue, CoreError, ErrorKind, IngestRequest, LedgerRecord, append,
    ingest_file, init, repair_manifest, status, verify,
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
    },
    #[command(about = "Summarize captures, items, assertions and receipts")]
    Status,
    #[command(
        about = "Recover a torn ledger tail, rebuild manifest.json and quarantine unreferenced raw files"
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

#[derive(Serialize)]
struct DensityOutput {
    transmittance: f64,
    base_transmittance: f64,
    epsilon: f64,
    relative_optical_density: f64,
}

#[derive(Serialize)]
struct SealedReceipt<'a> {
    entry_sha256: &'a Sha256Digest,
    sequence: usize,
    record: Box<serde_json::value::RawValue>,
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
struct ErrorOutput<'a> {
    error_kind: ErrorKindOutput,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    issue: Option<&'a platenpus_core::IssueKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    archive_issue: Option<&'a ArchiveIssue>,
}

impl ErrorOutput<'_> {
    fn new(kind: ErrorKindOutput, message: String) -> Self {
        Self {
            error_kind: kind,
            message,
            issue: None,
            archive_issue: None,
        }
    }

    fn report(&self) -> ExitCode {
        match serde_json::to_string(self) {
            Ok(text) => eprintln!("{text}"),
            Err(error) => eprintln!("{}: {error}", self.message),
        }
        ExitCode::FAILURE
    }
}

impl CliError {
    fn output(&self) -> ErrorOutput<'_> {
        match self {
            Self::Core(error) => ErrorOutput {
                error_kind: ErrorKindOutput::Core(error.kind()),
                message: error.to_string(),
                issue: error.issue(),
                archive_issue: error.archive_issue(),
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

fn sealed_receipt(receipt: &AppendReceipt) -> SealedReceipt<'_> {
    SealedReceipt {
        entry_sha256: receipt.entry_sha256(),
        sequence: receipt.sequence,
        record: receipt.record_raw().to_owned(),
    }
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
            capture_id,
            batch_id,
            side,
            captured_at,
        } => emit(&ingest_file(
            root,
            IngestRequest {
                source_path: source,
                capture_id,
                batch_id,
                side,
                captured_at_utc: captured_at,
                producer_version: ProducerVersion::new(PRODUCER_VERSION)
                    .map_err(CoreError::from)?,
            },
        )?),
        Command::Append { record } => {
            let text =
                std::fs::read_to_string(&record).map_err(|error| CoreError::io(&record, error))?;
            emit(&sealed_receipt(&append(
                root,
                LedgerRecord::from_json(&text)?,
            )?))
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
