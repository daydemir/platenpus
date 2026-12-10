use platenpus_contracts::{
    ActualSettings, Backend, BitDepth, Device, MediaSource, NonBlankText, RequestedSettings,
    TransferFunction, Transport,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::HardwareScan;
use crate::bitdepth::{self, ImageInspection};
use crate::error::AcquireError;
use crate::process::{failure_detail, run_helper};

const BACKEND_NAME: &str = "platenpus-sane";
const BACKEND_VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaneDevice {
    pub id: String,
    pub vendor: String,
    pub model: String,
    pub kind: String,
}

impl SaneDevice {
    fn device(&self) -> Result<Device, AcquireError> {
        let fallback = NonBlankText::new(self.id.clone())?;
        let manufacturer = NonBlankText::new(self.vendor.trim())
            .or_else(|_| NonBlankText::new(self.model.trim()))
            .unwrap_or(fallback);
        let model =
            NonBlankText::new(self.model.trim()).or_else(|_| NonBlankText::new(self.id.clone()))?;
        Ok(Device {
            manufacturer,
            model,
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

impl Default for SaneAdapter {
    fn default() -> Self {
        Self {
            binary: PathBuf::from("scanimage"),
            timeout: DEFAULT_TIMEOUT,
        }
    }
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
            return Err(AcquireError::HelperFailed {
                detail: failure_detail(&output),
            });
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
        require_true_16bit: bool,
    ) -> Result<HardwareScan, AcquireError> {
        let depth = settings.bit_depth_per_channel.bits();
        let dpi = dpi_argument(settings.dpi.get())?;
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
            return Err(AcquireError::HelperFailed {
                detail: failure_detail(&output),
            });
        }
        if output.stdout.is_empty() {
            return Err(AcquireError::Protocol(
                "scanimage returned no image bytes".to_owned(),
            ));
        }
        let inspection = bitdepth::inspect_bytes_with(&output.stdout, require_true_16bit)?;
        build_scan(device, settings, inspection, output.stdout)
    }
}

fn build_scan(
    device: &SaneDevice,
    settings: &RequestedSettings,
    inspection: ImageInspection,
    bytes: Vec<u8>,
) -> Result<HardwareScan, AcquireError> {
    Ok(HardwareScan {
        transport: Transport::Sane,
        device: device.device()?,
        backend: Backend {
            name: NonBlankText::new(BACKEND_NAME)?,
            version: NonBlankText::new(BACKEND_VERSION)?,
        },
        requested: settings.clone(),
        actual: ActualSettings {
            dpi_x: settings.dpi,
            dpi_y: settings.dpi,
            bit_depth_per_channel: inspection.effective_bit_depth,
            effective_bit_depth_verified: !inspection.padded_bit_depth,
            ir_verified_non_synthetic: false,
        },
        transfer_function: TransferFunction::Unknown,
        inspection,
        bytes,
    })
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

fn dpi_argument(dpi: f64) -> Result<u32, AcquireError> {
    let rounded = dpi.round();
    if !(1.0..=100_000.0).contains(&rounded) {
        return Err(AcquireError::InvalidRequest(format!(
            "resolution {dpi} is outside the scanner range"
        )));
    }
    Ok(rounded as u32)
}

fn parse_device_line(line: &str) -> Option<SaneDevice> {
    let mut parts = line.split('|');
    let id = parts.next()?.trim();
    let vendor = parts.next()?.trim();
    let model = parts.next()?.trim();
    let kind = parts.next().unwrap_or("").trim();
    let id = NonBlankText::new(id.to_owned()).ok()?;
    Some(SaneDevice {
        id: id.into(),
        vendor: vendor.to_owned(),
        model: model.to_owned(),
        kind: kind.to_owned(),
    })
}
