use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

fn main() -> ExitCode {
    let path = heartbeat_path(std::env::args().skip(1));
    loop {
        if let Err(message) = beat(&path) {
            let _ = writeln!(std::io::stderr(), "{message}");
            return ExitCode::FAILURE;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn heartbeat_path(mut args: impl Iterator<Item = String>) -> PathBuf {
    args.find_map(|arg| arg.strip_prefix("--heartbeat=").map(PathBuf::from))
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!(
                "platenpus-stalled-helper-{}.beats",
                std::process::id()
            ))
        })
}

fn beat(path: &Path) -> Result<(), String> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|source| format!("heartbeat open failed: {source}"))?;
    file.write_all(b".")
        .and_then(|()| file.flush())
        .map_err(|source| format!("heartbeat write failed: {source}"))
}
