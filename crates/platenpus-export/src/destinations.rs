mod apple;
mod folder;
mod google;
mod immich;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use platenpus_contracts::{
    BackHandling, Destination, DestinationKind, ExportIntentAndReceipt, FieldOutcome,
    FieldProjectionPolicy, FieldTarget, NonBlankText, Sha256Digest, SideSelection,
};
use platenpus_core::hash_bytes;
use serde::Deserialize;

use self::apple::{AppleOperation, apple};
use self::folder::{FolderFiles, canonical_destination};
use self::google::{google_lookup, google_submit};
use self::immich::{immich_lookup, immich_metadata, immich_submit};
use crate::ExportError;
use crate::accounting::field_outcomes_for;
use crate::http::{Exchange, Response};
use crate::pipeline::{Payload, artifact_stem};
use crate::xmp::iso_date;

pub use crate::http::{ApiToken, HttpEndpoint};

#[derive(Debug, Clone)]
pub enum ExportDestination {
    ArchivalFolder {
        directory: PathBuf,
    },
    Immich {
        endpoint: HttpEndpoint,
        target_id: NonBlankText,
        api_key: ApiToken,
    },
    GooglePhotos {
        endpoint: HttpEndpoint,
        target_id: NonBlankText,
        token: ApiToken,
    },
    ApplePhotos {
        bridge: PathBuf,
        target_id: NonBlankText,
    },
}

impl ExportDestination {
    pub(crate) fn resolve(&mut self, root: &Path) -> Result<(), ExportError> {
        if let Self::ArchivalFolder { directory } = self {
            let resolved = canonical_destination(&std::path::absolute(&directory)?)?;
            if resolved.starts_with(fs::canonicalize(root.join("archive"))?) {
                return Err(ExportError::InvalidProjection);
            }
            *directory = resolved;
        }
        Ok(())
    }

    pub(crate) fn contract(&self) -> Result<Destination, ExportError> {
        let (kind, target_id, version) = match self {
            Self::ArchivalFolder { directory } => (
                DestinationKind::ArchivalFolder,
                NonBlankText::new(directory.to_str().ok_or(ExportError::InvalidProjection)?)?,
                "archival_folder_mwg_2",
            ),
            Self::Immich { target_id, .. } => (
                DestinationKind::Immich,
                target_id.clone(),
                "immich_face_api_v1",
            ),
            Self::GooglePhotos { target_id, .. } => (
                DestinationKind::GooglePhotos,
                target_id.clone(),
                "google_photos_appendonly_v1",
            ),
            Self::ApplePhotos { target_id, .. } => (
                DestinationKind::ApplePhotos,
                target_id.clone(),
                "photokit_bridge_v1",
            ),
        };
        Ok(Destination {
            kind,
            target_id,
            contract_version: NonBlankText::new(version)?,
        })
    }

    pub(crate) fn identity(&self) -> Sha256Digest {
        match self {
            Self::Immich { endpoint, .. } | Self::GooglePhotos { endpoint, .. } => {
                hash_bytes(endpoint.identity().as_bytes())
            }
            Self::ArchivalFolder { directory } => {
                hash_bytes(directory.as_os_str().as_encoded_bytes())
            }
            Self::ApplePhotos { bridge, .. } => hash_bytes(bridge.as_os_str().as_encoded_bytes()),
        }
    }

    pub(crate) fn check_data(&self, bytes: &[u8]) -> Result<(), ExportError> {
        match self {
            Self::Immich { api_key, .. } => api_key.check(bytes),
            Self::GooglePhotos { token, .. } => token.check(bytes),
            _ => Ok(()),
        }
    }

    pub(crate) fn check_receipt(
        &self,
        receipt: &ExportIntentAndReceipt,
    ) -> Result<(), ExportError> {
        self.check_data(&serde_json::to_vec(receipt).map_err(|_| ExportError::InvalidPayload)?)
    }

    pub(crate) fn validate(
        &self,
        sides: SideSelection,
        back: BackHandling,
    ) -> Result<(), ExportError> {
        if back == BackHandling::MultiPageTiffOnly {
            return Err(ExportError::InvalidProjection);
        }
        match self {
            Self::ApplePhotos { bridge, .. } if !cfg!(target_os = "macos") || !bridge.is_file() => {
                Err(ExportError::BackendUnavailable)
            }
            Self::GooglePhotos { endpoint, .. } if !endpoint.is_loopback() => {
                Err(ExportError::InvalidEndpoint)
            }
            Self::Immich { .. } | Self::GooglePhotos { .. }
                if sides != SideSelection::FrontPrimary
                    || back != BackHandling::ArchiveOnlyCaptionRef =>
            {
                Err(ExportError::InvalidProjection)
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn outcomes(
        &self,
        payload: &Payload,
        policy: &FieldProjectionPolicy,
    ) -> BTreeMap<FieldTarget, FieldOutcome> {
        use FieldOutcome::*;
        use FieldTarget::*;
        let kind = match self {
            Self::ArchivalFolder { .. } => DestinationKind::ArchivalFolder,
            Self::Immich { .. } => DestinationKind::Immich,
            Self::GooglePhotos { .. } => DestinationKind::GooglePhotos,
            Self::ApplePhotos { .. } => DestinationKind::ApplePhotos,
        };
        let mut outcomes = field_outcomes_for(kind, &payload.metadata, policy);
        match self {
            Self::GooglePhotos { .. } => {
                outcomes.insert(Date, Unobservable);
            }
            Self::Immich { .. } => {
                let date = policy
                    .edtf_display_anchor_used
                    .as_ref()
                    .or(payload.metadata.edtf.as_ref())
                    .and_then(iso_date);
                outcomes.insert(
                    Date,
                    if date.is_some_and(|date| date.len() == 10) {
                        Normalized
                    } else {
                        Unobservable
                    },
                );
            }
            Self::ArchivalFolder { .. } | Self::ApplePhotos { .. } if payload.front.is_none() => {
                outcomes.insert(Orientation, Unobservable);
            }
            _ => {}
        }
        outcomes
    }

    pub(crate) fn submit(
        &self,
        receipt: &ExportIntentAndReceipt,
        payload: &Payload,
    ) -> Result<Exchange<NonBlankText>, ExportError> {
        match self {
            Self::ArchivalFolder { directory } => {
                let files = FolderFiles::new(receipt, payload)?;
                files.publish(directory)?;
                Ok(Exchange::Ack(files.id))
            }
            Self::Immich {
                endpoint,
                api_key,
                target_id,
            } => immich_submit(endpoint, api_key, target_id, receipt, payload),
            Self::GooglePhotos {
                endpoint,
                token,
                target_id,
            } => google_submit(endpoint, token, target_id, receipt, payload),
            Self::ApplePhotos { bridge, target_id } => Ok(
                match apple(bridge, target_id, receipt, payload, AppleOperation::Submit)? {
                    Some(id) => Exchange::Ack(id),
                    None => Exchange::LostAck,
                },
            ),
        }
    }

    pub(crate) fn reconcile(
        &self,
        receipt: &ExportIntentAndReceipt,
        payload: &Payload,
    ) -> Result<Option<NonBlankText>, ExportError> {
        match self {
            Self::ArchivalFolder { directory } => {
                let files = FolderFiles::new(receipt, payload)?;
                Ok(files.present(directory)?.then_some(files.id))
            }
            Self::Immich {
                endpoint,
                api_key,
                target_id,
            } => immich_lookup(endpoint, api_key, target_id, receipt),
            Self::GooglePhotos {
                endpoint, token, ..
            } => google_lookup(endpoint, token, receipt, payload),
            Self::ApplePhotos { bridge, target_id } => apple(
                bridge,
                target_id,
                receipt,
                payload,
                AppleOperation::Reconcile,
            ),
        }
    }

    pub(crate) fn finish(
        &self,
        id: &NonBlankText,
        payload: &Payload,
        policy: &FieldProjectionPolicy,
    ) -> Result<Exchange<NonBlankText>, ExportError> {
        self.check_data(id.as_str().as_bytes())?;
        if let Self::Immich {
            endpoint, api_key, ..
        } = self
            && !immich_metadata(endpoint, api_key, id, &payload.metadata, policy)?
        {
            return Ok(Exchange::LostAck);
        }
        Ok(Exchange::Ack(id.clone()))
    }
}

fn successful(response: Exchange<Response>) -> Result<Option<Response>, ExportError> {
    match response {
        Exchange::Ack(response) if (200..300).contains(&response.status) => Ok(Some(response)),
        Exchange::Ack(response) => Err(ExportError::Rejected(response.status)),
        Exchange::LostAck => Ok(None),
    }
}

fn lookup_response(response: Exchange<Response>) -> Result<Response, ExportError> {
    successful(response)
        .ok()
        .flatten()
        .ok_or(ExportError::ReconciliationUnavailable)
}

fn lookup_json<T: serde::de::DeserializeOwned>(
    response: Exchange<Response>,
) -> Result<T, ExportError> {
    lookup_response(response)?
        .json()
        .ok_or(ExportError::ReconciliationUnavailable)
}

fn remote_id(token: &ApiToken, raw: &str) -> Result<NonBlankText, ExportError> {
    token.check(raw.as_bytes())?;
    NonBlankText::new(raw).map_err(|_| ExportError::ReconciliationUnavailable)
}

#[derive(Deserialize)]
struct AssetId {
    id: String,
}

fn exchange_id(response: Option<Response>, token: &ApiToken) -> Exchange<NonBlankText> {
    match response
        .and_then(|response| response.json::<AssetId>())
        .and_then(|asset| remote_id(token, &asset.id).ok())
    {
        Some(id) => Exchange::Ack(id),
        None => Exchange::LostAck,
    }
}

fn media_name(receipt: &ExportIntentAndReceipt, payload: &Payload) -> Result<String, ExportError> {
    Ok(format!(
        "{}.{}",
        artifact_stem(receipt)?,
        payload.primary()?.format.extension()
    ))
}
