use platenpus_contracts::{NonBlankText, Sha256Digest};
use serde::{Deserialize, Serialize};

use crate::EnrichError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum SpdxLicense {
    #[serde(rename = "Apache-2.0")]
    #[cfg_attr(feature = "cli", value(name = "Apache-2.0"))]
    Apache2,
    #[serde(rename = "MIT")]
    #[cfg_attr(feature = "cli", value(name = "MIT"))]
    Mit,
    #[serde(rename = "BSD-3-Clause")]
    #[cfg_attr(feature = "cli", value(name = "BSD-3-Clause"))]
    Bsd3Clause,
    #[serde(rename = "CC-BY-NC-4.0")]
    #[cfg_attr(feature = "cli", value(name = "CC-BY-NC-4.0"))]
    CcByNc,
    #[cfg_attr(feature = "cli", value(name = "Proprietary"))]
    Proprietary,
    #[cfg_attr(feature = "cli", value(name = "Unknown"))]
    Unknown,
}

impl SpdxLicense {
    pub const fn is_permissive_open_source(self) -> bool {
        matches!(self, Self::Apache2 | Self::Mit | Self::Bsd3Clause)
    }

    pub fn validate_permissive(self, model_id: &NonBlankText) -> Result<(), EnrichError> {
        if !self.is_permissive_open_source() {
            return Err(EnrichError::DisallowedModelLicense(model_id.clone()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    FaceDetector,
    FaceEmbedder,
    BackOcr,
    BackVlm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalModelSpec {
    pub id: NonBlankText,
    pub role: ModelRole,
    pub license: SpdxLicense,
    pub sha256: Sha256Digest,
    pub local_only: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct RegisteredModel {
    pub id: &'static str,
    pub role: ModelRole,
    pub license: SpdxLicense,
    pub sha256_hex: &'static str,
}

pub const ALLOWED_MODELS: [RegisteredModel; 2] = [
    RegisteredModel {
        id: "yunet-2023mar",
        role: ModelRole::FaceDetector,
        license: SpdxLicense::Mit,
        sha256_hex: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
    },
    RegisteredModel {
        id: "fal/AuraFace-v1",
        role: ModelRole::FaceEmbedder,
        license: SpdxLicense::Apache2,
        sha256_hex: "a7933ea5330113b01c9b60351d8f4c33003f145d8470ac5f0e52ee2effe25c60",
    },
];

fn registered(id: &NonBlankText, license: SpdxLicense) -> Result<RegisteredModel, EnrichError> {
    let entry = ALLOWED_MODELS
        .into_iter()
        .find(|entry| entry.id == id.as_str())
        .ok_or_else(|| EnrichError::UnknownModel(id.clone()))?;
    license.validate_permissive(id)?;
    if license != entry.license {
        return Err(EnrichError::DisallowedModelLicense(id.clone()));
    }
    Ok(entry)
}

pub fn validate_model_spec(spec: &LocalModelSpec) -> Result<(), EnrichError> {
    let entry = registered(&spec.id, spec.license)?;
    if !spec.local_only {
        return Err(EnrichError::NetworkModelForbidden(spec.id.clone()));
    }
    if spec.role != entry.role || spec.sha256.hex() != entry.sha256_hex {
        return Err(EnrichError::ModelMismatch(spec.id.clone()));
    }
    Ok(())
}

pub fn registered_model(
    id: NonBlankText,
    license: SpdxLicense,
) -> Result<LocalModelSpec, EnrichError> {
    let entry = registered(&id, license)?;
    Ok(LocalModelSpec {
        id,
        role: entry.role,
        license,
        sha256: Sha256Digest::from_hex(entry.sha256_hex)?,
        local_only: true,
    })
}
