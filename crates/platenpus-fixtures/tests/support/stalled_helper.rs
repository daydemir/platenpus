use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

const HEARTBEAT: &str = "platenpus-stalled-helper.beats";

fn main() -> ExitCode {
    loop {
        if let Err(message) = beat() {
            let _ = writeln!(std::io::stderr(), "{message}");
            return ExitCode::FAILURE;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn beat() -> Result<(), String> {
    let path = std::env::temp_dir().join(HEARTBEAT);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|source| format!("heartbeat open failed: {source}"))?;
    file.write_all(b".")
        .and_then(|()| file.flush())
        .map_err(|source| format!("heartbeat write failed: {source}"))
}
