use platenpus_contracts::{
    BitDepth, Device, MediaSource, NonBlankText, RequestedSettings, TransferFunction, Transport,
};
use std::path::PathBuf;
use std::time::Duration;

use crate::bitdepth;
use crate::error::{AcquireError, ProtocolFault};
use crate::process::{failure_detail, run_helper};
use crate::{CancelToken, HardwareScan, backend, requested_dpi};

const BACKEND_NAME: &str = "platenpus-sane";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaneDevice {
    pub id: NonBlankText,
    pub vendor: NonBlankText,
    pub model: NonBlankText,
}

impl SaneDevice {
    fn device(&self) -> Result<Device, AcquireError> {
        Ok(Device {
            manufacturer: self.vendor.clone(),
            model: self.model.clone(),
            transport: Transport::Sane,
            serial_hash: None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaneAdapter {
    binary: PathBuf,
    timeout: Duration,
    arguments: Vec<String>,
}

impl SaneAdapter {
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            timeout: DEFAULT_TIMEOUT,
            arguments: Vec::new(),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_arguments(mut self, arguments: impl IntoIterator<Item = String>) -> Self {
        self.arguments = arguments.into_iter().collect();
        self
    }

    pub fn list_devices(&self) -> Result<Vec<SaneDevice>, AcquireError> {
        let mut arguments = vec!["--formatted-device-list=%d|%v|%m|%t%n".to_owned()];
        arguments.extend(self.arguments.iter().cloned());
        let output = run_helper(
            &self.binary,
            &arguments,
            self.timeout,
            Transport::Sane,
            &CancelToken::default(),
        )?;
        if !output.success {
            return Err(AcquireError::helper_failed(failure_detail(&output)));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut devices = text
            .lines()
            .filter_map(parse_device_line)
            .collect::<Vec<_>>();
        devices.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        Ok(devices)
    }

    pub fn scan(
        &self,
        device: &SaneDevice,
        settings: &RequestedSettings,
    ) -> Result<Vec<HardwareScan>, AcquireError> {
        self.scan_with_cancel(device, settings, &CancelToken::default())
    }

    pub fn scan_with_cancel(
        &self,
        device: &SaneDevice,
        settings: &RequestedSettings,
        cancel: &CancelToken,
    ) -> Result<Vec<HardwareScan>, AcquireError> {
        cancel.check()?;
        if settings.request_ir {
            return Err(AcquireError::UnsupportedIr);
        }
        let depth = settings.bit_depth_per_channel.bits();
        let dpi = requested_dpi(settings)?;
        let mut arguments = vec![
            format!("--device-name={}", device.id.as_str()),
            "--format=tiff".to_owned(),
            format!("--resolution={dpi}"),
            format!("--mode={}", sane_mode(settings.bit_depth_per_channel)),
            format!("--source={}", sane_source(settings.media_source)),
            format!("--depth={depth}"),
        ];
        arguments.extend(self.arguments.iter().cloned());
        let batch = if matches!(
            settings.media_source,
            MediaSource::AdfSimplex | MediaSource::AdfDuplex
        ) {
            let directory = tempfile::Builder::new()
                .prefix("platenpus-sane-")
                .tempdir()
                .map_err(|source| AcquireError::io(std::env::temp_dir(), source))?;
            let pattern = directory.path().join("p%04d.tif");
            let pattern = pattern.to_str().ok_or_else(|| {
                AcquireError::io(
                    &pattern,
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "non-UTF-8 batch path"),
                )
            })?;
            arguments.push(format!("--batch={pattern}"));
            Some(directory)
        } else {
            None
        };
        let output = run_helper(
            &self.binary,
            &arguments,
            self.timeout,
            Transport::Sane,
            cancel,
        )?;
        cancel.check()?;
        if !output.success {
            return Err(AcquireError::helper_failed(failure_detail(&output)));
        }
        let pages = match &batch {
            Some(directory) => read_batch(directory.path())?,
            None if output.stdout.is_empty() => Vec::new(),
            None => vec![output.stdout],
        };
        if pages.is_empty() {
            return Err(AcquireError::protocol(ProtocolFault::EmptyScan));
        }
        let device = device.device()?;
        let backend = backend(BACKEND_NAME)?;
        let scans = pages
            .into_iter()
            .map(|bytes| {
                cancel.check()?;
                let inspection = bitdepth::inspect_bytes(&bytes)?;
                HardwareScan::measured(
                    device.clone(),
                    backend.clone(),
                    settings,
                    TransferFunction::Unknown,
                    inspection,
                    bytes,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        cancel.check()?;
        Ok(scans)
    }
}

fn read_batch(directory: &std::path::Path) -> Result<Vec<Vec<u8>>, AcquireError> {
    let mut paths = Vec::new();
    for entry in
        std::fs::read_dir(directory).map_err(|source| AcquireError::io(directory, source))?
    {
        let entry = entry.map_err(|source| AcquireError::io(directory, source))?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with('p') && name.ends_with(".tif"))
        {
            paths.push(entry.path());
        }
    }
    paths.sort();
    paths
        .into_iter()
        .map(|path| std::fs::read(&path).map_err(|source| AcquireError::io(path, source)))
        .collect()
}

const fn sane_mode(bit_depth: BitDepth) -> &'static str {
    match bit_depth {
        BitDepth::Bit1 => "Lineart",
        _ => "Color",
    }
}

const fn sane_source(source: MediaSource) -> &'static str {
    match source {
        MediaSource::Platen => "Flatbed",
        MediaSource::AdfSimplex => "ADF",
        MediaSource::AdfDuplex => "ADF Duplex",
        MediaSource::TpuNegative | MediaSource::TpuPositive => "Transparency Adapter",
    }
}

fn parse_device_line(line: &str) -> Option<SaneDevice> {
    let mut parts = line.split('|');
    let id = NonBlankText::new(parts.next()?.trim().to_owned()).ok()?;
    let vendor = NonBlankText::new(parts.next()?.trim().to_owned()).ok()?;
    let model = NonBlankText::new(parts.next()?.trim().to_owned()).ok()?;
    Some(SaneDevice { id, vendor, model })
}
