#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use clap::{Parser, Subcommand, ValueEnum, value_parser};
use platenpus_contracts::{
    BatchId, PhysicalSide, ProducerVersion, RecordId, UtcTimestamp, relative_optical_density,
};
use platenpus_core::{
    ErrorKind, IngestRequest, ingest_file, init, repair_manifest, status, verify,
};
use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;

const PRODUCER_VERSION: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));
#[derive(Debug, Clone, Copy, ValueEnum)]
enum SideArg {
    Front,
    Back,
    DuplexFront,
    DuplexBack,
    FilmStrip,
    Unknown,
}

impl From<SideArg> for PhysicalSide {
    fn from(value: SideArg) -> Self {
        match value {
            SideArg::Front => Self::Front,
            SideArg::Back => Self::Back,
            SideArg::DuplexFront => Self::DuplexFront,
            SideArg::DuplexBack => Self::DuplexBack,
            SideArg::FilmStrip => Self::FilmStrip,
            SideArg::Unknown => Self::Unknown,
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
        #[arg(long, value_parser = value_parser!(RecordId))]
        capture_id: RecordId,
        #[arg(long, value_parser = value_parser!(BatchId))]
        batch_id: BatchId,
        #[arg(long, value_enum, value_name = "SIDE")]
        side: SideArg,
        #[arg(long, value_name = "RFC3339")]
        captured_at: UtcTimestamp,
    },
    #[command(about = "Verify ledger hash chain, manifest and every asset")]
    Verify,
    #[command(about = "Summarize captures, items, assertions and receipts")]
    Status,
    #[command(
        about = "Recover a torn ledger tail, rebuild manifest.json and quarantine unreferenced raw files"
    )]
    RepairManifest,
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

#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error(transparent)]
    Core(#[from] platenpus_core::CoreError),
    #[error(transparent)]
    Contract(#[from] platenpus_contracts::ContractError),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("verification failed with {0} issue(s)")]
    VerificationFailed(usize),
}

impl CliError {
    fn kind(&self) -> ErrorKind {
        match self {
            Self::Core(error) => error.kind(),
            Self::Contract(_) => ErrorKind::Contract,
            Self::Json(_) => ErrorKind::Json,
            Self::VerificationFailed(_) => ErrorKind::VerificationFailed,
        }
    }
}

#[derive(Serialize)]
struct ErrorOutput {
    error_kind: ErrorKind,
    message: String,
}

fn emit<T: Serialize>(value: &T) -> Result<(), CliError> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn run(cli: Cli) -> Result<(), CliError> {
    let root = cli.root.as_path();
    match cli.command {
        Command::Init => emit(&init(root)?),
        Command::Status => emit(&status(root)?),
        Command::RepairManifest => emit(&repair_manifest(root)?),
        Command::Verify => {
            let report = verify(root)?;
            emit(&report)?;
            if report.ok {
                Ok(())
            } else {
                Err(CliError::VerificationFailed(
                    report.issues.len() + report.archive_issues.len(),
                ))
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
                side: side.into(),
                captured_at_utc: captured_at,
                producer_version: ProducerVersion::new(PRODUCER_VERSION)?,
            },
        )?),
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
            )?,
        }),
    }
}

fn main() -> ExitCode {
    match Cli::try_parse() {
        Ok(cli) => match run(cli) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => fail(error.kind(), error.to_string()),
        },
        Err(error) if !error.use_stderr() => {
            let _ = error.print();
            ExitCode::SUCCESS
        }
        Err(error) => fail(ErrorKind::InvalidArguments, error.to_string()),
    }
}

fn fail(kind: ErrorKind, message: String) -> ExitCode {
    match serde_json::to_string(&ErrorOutput {
        error_kind: kind,
        message,
    }) {
        Ok(text) => eprintln!("{text}"),
        Err(error) => eprintln!("{{\"error_kind\":\"json\",\"message\":\"{error}\"}}"),
    }
    ExitCode::FAILURE
}
