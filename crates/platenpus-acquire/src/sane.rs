use platenpus_contracts::{
    BitDepth, Device, MediaSource, NonBlankText, RequestedSettings, TransferFunction, Transport,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::bitdepth::{self, BitDepthRequirement};
use crate::error::{AcquireError, ProtocolFault};
use crate::process::{failure_detail, run_helper};
use crate::{HardwareScan, backend, requested_dpi};

const BACKEND_NAME: &str = "platenpus-sane";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaneDevice {
    pub id: String,
    pub vendor: String,
    pub model: String,
}

impl SaneDevice {
    fn device(&self) -> Result<Device, AcquireError> {
        Ok(Device {
            manufacturer: NonBlankText::new(self.vendor.trim())?,
            model: NonBlankText::new(self.model.trim())?,
            transport: Transport::Sane,
            serial_hash: None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaneAdapter {
    binary: PathBuf,
    timeout: Duration,
}

impl SaneAdapter {
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn binary(&self) -> &Path {
        self.binary.as_path()
    }

    pub fn list_devices(&self) -> Result<Vec<SaneDevice>, AcquireError> {
        let output = run_helper(
            &self.binary,
            &["--formatted-device-list=%d|%v|%m|%t%n".to_owned()],
            self.timeout,
            Transport::Sane,
        )?;
        if !output.success {
            return Err(AcquireError::helper_failed(failure_detail(&output)));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut devices = text
            .lines()
            .filter_map(parse_device_line)
            .collect::<Vec<_>>();
        devices.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(devices)
    }

    pub fn scan(
        &self,
        device: &SaneDevice,
        settings: &RequestedSettings,
        requirement: BitDepthRequirement,
    ) -> Result<HardwareScan, AcquireError> {
        if settings.request_ir {
            return Err(AcquireError::UnsupportedIr);
        }
        let depth = settings.bit_depth_per_channel.bits();
        let dpi = requested_dpi(settings)?;
        let output = run_helper(
            &self.binary,
            &[
                format!("--device-name={}", device.id),
                "--format=tiff".to_owned(),
                format!("--resolution={dpi}"),
                format!("--mode={}", sane_mode(settings.bit_depth_per_channel)),
                format!("--source={}", sane_source(settings.media_source)),
                format!("--depth={depth}"),
            ],
            self.timeout,
            Transport::Sane,
        )?;
        if !output.success {
            return Err(AcquireError::helper_failed(failure_detail(&output)));
        }
        if output.stdout.is_empty() {
            return Err(AcquireError::protocol(ProtocolFault::EmptyScan));
        }
        let inspection = bitdepth::inspect_bytes_with(&output.stdout, requirement)?;
        Ok(HardwareScan::measured(
            device.device()?,
            backend(BACKEND_NAME)?,
            settings,
            TransferFunction::Unknown,
            inspection,
            output.stdout,
        ))
    }
}

const fn sane_mode(bit_depth: BitDepth) -> &'static str {
    match bit_depth {
        BitDepth::Bit1 => "Lineart",
        _ => "Color",
    }
}

const fn sane_source(source: MediaSource) -> &'static str {
    match source {
        MediaSource::Platen => "Platen",
        MediaSource::AdfSimplex => "ADF",
        MediaSource::AdfDuplex => "ADF Duplex",
        MediaSource::TpuNegative | MediaSource::TpuPositive => "Transparency Adapter",
    }
}

fn parse_device_line(line: &str) -> Option<SaneDevice> {
    let mut parts = line.split('|');
    let id = parts.next()?.trim();
    let vendor = parts.next()?.trim();
    let model = parts.next()?.trim();
    let id = NonBlankText::new(id.to_owned()).ok()?;
    Some(SaneDevice {
        id: id.into(),
        vendor: vendor.to_owned(),
        model: model.to_owned(),
    })
}
