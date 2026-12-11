use platenpus_contracts::Transport;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{CancelToken, error::AcquireError};

#[cfg(unix)]
const INTERRUPT_GRACE: Duration = Duration::from_millis(500);

pub(crate) struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    pub(crate) fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn reap(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn interrupt(&mut self) {
        #[cfg(unix)]
        {
            if let Some(child) = self.child.as_ref() {
                let _ = Command::new("kill")
                    .arg("-INT")
                    .arg(child.id().to_string())
                    .status();
            }
            let deadline = Instant::now() + INTERRUPT_GRACE;
            while let Some(child) = self.child.as_mut() {
                match child.try_wait() {
                    Ok(Some(_)) => {
                        self.child.take();
                        return;
                    }
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    _ => break,
                }
            }
        }
        self.reap();
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.reap();
    }
}

pub(crate) struct HelperOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub(crate) fn run_helper(
    binary: &Path,
    args: &[String],
    timeout: Duration,
    transport: Transport,
    cancel: &CancelToken,
) -> Result<HelperOutput, AcquireError> {
    cancel.check()?;
    let mut command = Command::new(binary);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|source| AcquireError::BackendUnavailable {
            transport,
            detail: format!("{} could not start: {source}", binary.display()),
        })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || read_stream(stdout));
    let stderr_reader = std::thread::spawn(move || read_stream(stderr));
    let mut guard = ChildGuard::new(child);
    let status = wait_with_deadline(&mut guard, timeout, cancel);
    let out = joined(stdout_reader);
    let err = joined(stderr_reader);
    Ok(HelperOutput {
        success: status?,
        stdout: out?,
        stderr: err?,
    })
}

fn read_stream(stream: Option<impl Read + Send + 'static>) -> Result<Vec<u8>, AcquireError> {
    let mut bytes = Vec::new();
    if let Some(mut stream) = stream {
        stream
            .read_to_end(&mut bytes)
            .map_err(|source| AcquireError::helper_failed(format!("reading output: {source}")))?;
    }
    Ok(bytes)
}

fn joined(handle: JoinHandle<Result<Vec<u8>, AcquireError>>) -> Result<Vec<u8>, AcquireError> {
    handle.join().map_err(|_| {
        AcquireError::helper_failed("a scanner helper stream reader panicked while reading")
    })?
}

fn wait_with_deadline(
    guard: &mut ChildGuard,
    timeout: Duration,
    cancel: &CancelToken,
) -> Result<bool, AcquireError> {
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.is_cancelled() {
            guard.interrupt();
            return Err(AcquireError::Cancelled);
        }
        let poll = match guard.child.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(Some(status)) => Poll::Exited(status.success()),
                Ok(None) => Poll::Running,
                Err(source) => Poll::Failed(source),
            },
            None => Poll::Exited(false),
        };
        match poll {
            Poll::Exited(success) => {
                guard.child.take();
                return Ok(success);
            }
            Poll::Running if Instant::now() >= deadline => {
                guard.interrupt();
                return Err(AcquireError::Timeout {
                    millis: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                });
            }
            Poll::Running => std::thread::sleep(Duration::from_millis(5)),
            Poll::Failed(source) => {
                guard.reap();
                return Err(AcquireError::io("<scanner-helper>", source));
            }
        }
    }
}

enum Poll {
    Exited(bool),
    Running,
    Failed(std::io::Error),
}

pub(crate) fn failure_detail(output: &HelperOutput) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    let trimmed = text.trim();
    match trimmed.is_empty() {
        true => "scanner helper exited unsuccessfully".to_owned(),
        false => trimmed.chars().take(500).collect(),
    }
}
