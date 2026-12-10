use platenpus_contracts::{
    ActualSettings, Backend, Device, NonBlankText, RequestedSettings, Sha256Digest,
    TransferFunction, Transport,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::HardwareScan;
use crate::bitdepth::{self, ImageInspection};
use crate::error::AcquireError;
use crate::process::{failure_detail, run_helper};

const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsTarget {
    pub id: String,
    pub manufacturer: NonBlankText,
    pub model: NonBlankText,
    pub serial_hash: Option<Sha256Digest>,
}

impl OsTarget {
    fn device(&self, transport: Transport) -> Device {
        Device {
            manufacturer: self.manufacturer.clone(),
            model: self.model.clone(),
            transport,
            serial_hash: self.serial_hash.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsBridgeAdapter {
    transport: Transport,
    helper: PathBuf,
}

impl OsBridgeAdapter {
    pub fn new(transport: Transport, helper: Option<PathBuf>) -> Result<Self, AcquireError> {
        let expected = match transport {
            Transport::Ica => "macos",
            Transport::Wia | Transport::Twain => "windows",
            _ => {
                return Err(AcquireError::InvalidRequest(
                    "OS bridge supports only ImageCaptureCore and WIA/TWAIN".to_owned(),
                ));
            }
        };
        let actual = std::env::consts::OS;
        if actual != expected {
            return Err(AcquireError::BackendUnavailable {
                transport,
                detail: format!("{transport:?} is available only on {expected}, host is {actual}"),
            });
        }
        let helper = helper.unwrap_or_else(|| match transport {
            Transport::Ica => PathBuf::from("platenpus-ica-helper"),
            _ => PathBuf::from("platenpus-wia-helper"),
        });
        Ok(Self { transport, helper })
    }

    pub const fn transport(&self) -> Transport {
        self.transport
    }

    pub fn helper(&self) -> &Path {
        self.helper.as_path()
    }

    pub fn list_targets(&self) -> Result<Vec<OsTarget>, AcquireError> {
        let output = run_helper(
            &self.helper,
            &["--list-devices".to_owned()],
            TIMEOUT,
            self.transport,
        )?;
        if !output.success {
            return Err(AcquireError::HelperFailed {
                detail: failure_detail(&output),
            });
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut targets = text
            .lines()
            .filter_map(parse_target_line)
            .collect::<Vec<_>>();
        targets.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(targets)
    }

    pub fn acquire(
        &self,
        target: &OsTarget,
        settings: &RequestedSettings,
        require_true_16bit: bool,
    ) -> Result<HardwareScan, AcquireError> {
        let dpi = settings.dpi.get().round() as u32;
        let output = run_helper(
            &self.helper,
            &[
                format!("--device={}", target.id),
                format!("--dpi={dpi}"),
                format!("--depth={}", settings.bit_depth_per_channel.bits()),
                "--format=tiff".to_owned(),
            ],
            TIMEOUT,
            self.transport,
        )?;
        if !output.success {
            return Err(AcquireError::HelperFailed {
                detail: failure_detail(&output),
            });
        }
        if output.stdout.is_empty() {
            return Err(AcquireError::Protocol(
                "OS bridge helper returned no image bytes".to_owned(),
            ));
        }
        let inspection = bitdepth::inspect_bytes_with(&output.stdout, require_true_16bit)?;
        Ok(HardwareScan {
            transport: self.transport,
            device: target.device(self.transport),
            backend: Backend {
                name: NonBlankText::new(format!("platenpus-os-bridge-{:?}", self.transport))?,
                version: NonBlankText::new(env!("CARGO_PKG_VERSION"))?,
            },
            requested: settings.clone(),
            actual: actual_settings(settings, &inspection),
            transfer_function: TransferFunction::Unknown,
            inspection,
            bytes: output.stdout,
        })
    }
}

fn actual_settings(settings: &RequestedSettings, inspection: &ImageInspection) -> ActualSettings {
    ActualSettings {
        dpi_x: settings.dpi,
        dpi_y: settings.dpi,
        bit_depth_per_channel: inspection.effective_bit_depth,
        effective_bit_depth_verified: !inspection.padded_bit_depth,
        ir_verified_non_synthetic: false,
    }
}

fn parse_target_line(line: &str) -> Option<OsTarget> {
    let mut parts = line.split('|');
    let id = NonBlankText::new(parts.next()?.trim().to_owned()).ok()?;
    let manufacturer = NonBlankText::new(parts.next()?.trim().to_owned()).ok()?;
    let model = NonBlankText::new(parts.next()?.trim().to_owned()).ok()?;
    let serial_hash = parts
        .next()
        .map(str::trim)
        .filter(|serial| !serial.is_empty())
        .map(|serial| Sha256Digest::from_bytes(Sha256::digest(serial.as_bytes()).into()));
    Some(OsTarget {
        id: id.into(),
        manufacturer,
        model,
        serial_hash,
    })
}
