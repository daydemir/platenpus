#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use clap::{Parser, Subcommand};
use platenpus_contracts::relative_optical_density;
use platenpus_core::{ArchiveStore, IngestRequest};
use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;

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
    Init,
    Ingest {
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        capture_id: String,
        #[arg(long, default_value = "batch_manual_001")]
        batch_id: String,
        #[arg(long, default_value = "platenpus-cli/0.1.0")]
        producer_version: String,
        #[arg(long, default_value = "2026-12-08T00:00:00Z")]
        captured_at_utc: String,
    },
    DemoBox,
    Verify,
    Status,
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

fn emit<T: Serialize>(value: &T) -> Result<(), CliError> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn run(cli: Cli) -> Result<(), CliError> {
    let root = cli.root.as_path();
    match cli.command {
        Command::Init => emit(&ArchiveStore::init(root)?),
        Command::Status => emit(&ArchiveStore::status(root)?),
        Command::Verify => {
            let report = ArchiveStore::verify(root)?;
            emit(&report)?;
            if report.ok {
                Ok(())
            } else {
                Err(CliError::VerificationFailed(report.issues.len()))
            }
        }
        Command::DemoBox => {
            let report = ArchiveStore::seed_demo_box(root)?;
            emit(&report)?;
            if report.ok {
                Ok(())
            } else {
                Err(CliError::VerificationFailed(report.issues.len()))
            }
        }
        Command::Ingest {
            source,
            capture_id,
            batch_id,
            producer_version,
            captured_at_utc,
        } => {
            let request = IngestRequest {
                source_path: source.to_string_lossy().into_owned(),
                capture_id,
                batch_id,
                producer_version,
                captured_at_utc,
            };
            emit(&ArchiveStore::ingest_file(root, request)?)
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
            )?,
        }),
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
